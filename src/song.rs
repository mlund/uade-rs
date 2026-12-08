// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Playing a song as UADE does: boot its `score` (a stand-in for AmigaOS)
//! with an eagleplayer and a module in chip RAM, and answer the messages
//! score sends while it plays.
//!
//! Score and the host talk through a mailbox in low chip RAM: the host
//! fills in where everything is before boot; score writes a message number
//! and executes `TRAP #5`, and the host answers in memory before score's
//! handler returns.

mod companion;
mod hunk;

pub use companion::CompanionPath;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::board::GuestMemory;
use crate::{ChannelFrame, ChannelState, Filter, Host, Machine, Panning, StereoFrame};

/// Where UADE puts things, and the mailbox both sides read (UADE
/// `src/uade.c`, score `amigasrc/score/score.s`).
mod address {
    /// Module start and length (length 0: no module).
    pub(super) const MODULE: u32 = 0x100;
    pub(super) const MODULE_LENGTH: u32 = 0x104;
    /// Where the host copies the player's hunk file, and where score relocates it.
    pub(super) const PLAYER: u32 = 0x108;
    pub(super) const RELOCATED_PLAYER: u32 = 0x10C;
    pub(super) const USER_STACK_POINTER: u32 = 0x110;
    pub(super) const SUPERVISOR_STACK_POINTER: u32 = 0x114;
    /// Non-zero: play even if the player's check rejects the module.
    pub(super) const IGNORE_PLAYER_CHECK: u32 = 0x118;
    /// Non-zero: start at `SUBSONG` instead of the player's default.
    pub(super) const SET_SUBSONG: u32 = 0x11C;
    pub(super) const SUBSONG: u32 = 0x120;
    /// Non-zero: NTSC timing.
    pub(super) const NTSC: u32 = 0x124;
    pub(super) const NAME_POINTER: u32 = 0x128;
    /// Non-zero: score may report the song's end.
    pub(super) const SONG_END_ALLOWED: u32 = 0x12C;
    /// Score's message number; replies and arguments follow it.
    pub(super) const MESSAGE: u32 = 0x200;
    pub(super) const MESSAGE_ARGUMENT_1: u32 = 0x204;
    pub(super) const MESSAGE_ARGUMENT_2: u32 = 0x208;
    pub(super) const MESSAGE_ARGUMENT_3: u32 = 0x20C;
    pub(super) const MESSAGE_ARGUMENT_4: u32 = 0x210;
    pub(super) const MESSAGE_ARGUMENT_5: u32 = 0x214;
    /// A message from the host to score; zero for none.
    pub(super) const HOST_MESSAGE: u32 = 0x300;
    /// The module's (or, without one, the player's) name.
    pub(super) const NAME: u32 = 0x400;
    pub(super) const SCORE: u32 = 0x1000;
    pub(super) const USER_STACK: u32 = 0x8500;
    pub(super) const SUPERVISOR_STACK: u32 = 0x8F00;
    pub(super) const PLAYER_FILE: u32 = 0x9000;
}

/// Room for the name, terminator included.
const NAME_CAPACITY: usize = 1024;

/// UADE copies score's strings (names, debug text) into 256-byte buffers,
/// keeping at most 255 bytes.
const MESSAGE_STRING_CAPACITY: usize = 255;

/// Room UADE keeps between score's end and the user stack top.
const USER_STACK_ROOM: u32 = 0x1000;

/// Longest song position a player reports to the song-end helper.
const SONG_POSITION_CAPACITY: usize = 64;

/// Positions the song-end helper remembers, an hour's worth at 50 Hz as in
/// UADE; past that it stops detecting loops rather than grow.
const SONG_POSITIONS_REMEMBERED: usize = 3600 * 50;

/// Score messages via `TRAP #5`.
const SCORE_TRAP: u8 = 5;

/// UADE places the relocated player and the module on 4 KiB boundaries,
/// with gaps (the player's needs room after it: Hippel COSO writes there).
/// Address bits within a page.
const PAGE_OFFSET_BITS: u64 = 0xFFF;
const GAP_AFTER_PLAYER_FILE: u32 = 0x4000;
const GAP_AFTER_RELOCATED_PLAYER: u32 = 0x2000;

/// The files a song is made of.
#[derive(Debug, Clone, Copy)]
pub struct SongFiles<'a> {
    /// UADE's `score`, a flat 68k binary.
    pub score: &'a [u8],
    /// The eagleplayer: an AmigaOS hunk executable.
    pub player: &'a [u8],
    /// The module; `None` for players that contain their song.
    pub module: Option<&'a [u8]>,
    /// The module's file name (the player's without a module); players
    /// read it, some to find companion files.
    pub name: &'a str,
}

/// How to play the song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongOptions {
    /// Subsong to start; `None` for the player's default.
    pub subsong: Option<u32>,
    /// Emulated time a player may take to start output before the song is
    /// given up ([`EndReason::NeverStarted`]). Some players set up for many
    /// seconds, AHX among them.
    pub start_limit: Duration,
    /// Run the player even if its check rejects the module
    /// (eagleplayer.conf `ignore_player_check`).
    pub ignore_player_check: bool,
    /// Ignore the player's own song-end report, for players that report it
    /// wrongly (eagleplayer.conf `broken_song_end`).
    pub ignore_player_song_end: bool,
    /// Options the player asks for by name (eagleplayer.conf `epopt=`,
    /// e.g. `type:st24`).
    pub player_options: Vec<String>,
    /// The Amiga model whose output filters to copy.
    pub filter: Filter,
    /// How far left and right are mixed into each other.
    pub panning: Panning,
}

impl Default for SongOptions {
    fn default() -> Self {
        Self {
            subsong: None,
            start_limit: Duration::from_secs(60),
            ignore_player_check: false,
            ignore_player_song_end: false,
            player_options: Vec::new(),
            filter: Filter::default(),
            panning: Panning::default(),
        }
    }
}

/// Why [`Song::boot`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BootError {
    /// The player does not start with a hunk header.
    PlayerNotHunkFile,
    /// The player's header asks for resident libraries.
    PlayerHasResidentLibraries,
    /// The player ends inside its header.
    TruncatedPlayer,
    /// The player has no hunks, or only empty ones.
    EmptyPlayer,
    /// The module file is empty.
    EmptyModule,
    /// Score leaves the user stack less than UADE's 4 KiB below it.
    ScoreTooLarge {
        /// Bytes of score.
        length: usize,
    },
    /// The song ended before the player started output: it rejected the
    /// module, failed or never started.
    NotStarted(EndReason),
    /// Player and module need more than chip RAM.
    DoesNotFit {
        /// Bytes of chip RAM they need.
        needed: u64,
    },
}

impl std::fmt::Display for BootError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PlayerNotHunkFile => write!(formatter, "the player is not a hunk executable"),
            Self::PlayerHasResidentLibraries => {
                write!(formatter, "the player needs resident libraries")
            }
            Self::TruncatedPlayer => write!(formatter, "the player's hunk header is cut short"),
            Self::EmptyPlayer => write!(formatter, "the player has no code"),
            Self::EmptyModule => write!(formatter, "the module is empty"),
            Self::ScoreTooLarge { length } => {
                write!(formatter, "score is too large ({length} bytes)")
            }
            Self::NotStarted(reason) => write!(formatter, "{reason}"),
            Self::DoesNotFit { needed } => write!(
                formatter,
                "player and module need {needed} bytes; chip RAM has {}",
                Machine::CHIP_RAM_BYTES
            ),
        }
    }
}

impl std::error::Error for BootError {}

/// Where a song is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// The player is producing the song.
    Playing,
    /// Nothing more will play; output is silent.
    Ended(EndReason),
}

/// Why a song ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndReason {
    /// The player reached the end of the song.
    SongEnd,
    /// The player's check did not recognise the module.
    PlayerRejectedModule,
    /// The player hit an unexpected CPU exception.
    Crashed,
    /// The player could not be relocated, initialised or started.
    PlayerFailed,
    /// The player did not start output within
    /// [`SongOptions::start_limit`].
    NeverStarted,
}

impl std::fmt::Display for EndReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SongEnd => "the song ended",
            Self::PlayerRejectedModule => "the player does not recognise the module",
            Self::Crashed => "the player crashed",
            Self::PlayerFailed => "the player failed to start",
            Self::NeverStarted => "the player never started output",
        })
    }
}

/// What one [`Song::render`] call produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rendered {
    /// Leading frames the song played; the rest are silence after its end.
    pub played: usize,
    /// Where the song stands afterwards.
    pub status: Status,
}

/// The subsongs a player reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubsongRange {
    /// Lowest subsong number.
    pub first: u32,
    /// Highest subsong number.
    pub last: u32,
    /// The subsong playing.
    pub current: u32,
}

/// Names score reported for the song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SongInfo {
    /// The eagleplayer's own name.
    pub player_name: Option<String>,
    /// The song's title as the module states it.
    pub module_name: Option<String>,
    /// The music format, e.g. "AHX".
    pub format_name: Option<String>,
}

/// Files a player asks for besides its module (e.g. `ENV:EaglePlayer/ahx`
/// waveforms, or a sample file next to the module). The song resolves the
/// Amiga path; the implementation only fetches the bytes.
pub trait CompanionFiles {
    /// The file's contents, or `None` if there is no such file.
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>>;

    /// Whether the file is there. Override to avoid reading it.
    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        self.load(path).is_some()
    }
}

/// No companion files.
impl CompanionFiles for () {
    fn load(&mut self, _path: CompanionPath<'_>) -> Option<Vec<u8>> {
        None
    }
}

/// Companion files in memory, by Amiga path as [`CompanionPath`] spells it.
impl CompanionFiles for BTreeMap<String, Vec<u8>> {
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>> {
        self.get(&path.to_string()).cloned()
    }

    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        self.contains_key(&path.to_string())
    }
}

/// A song playing on its own machine.
///
/// Invariants:
/// - Output is silent until score reports the player has started, and
///   after the song has ended; an ended song stays ended.
/// - Every message score sends is answered before its handler returns;
///   messages this crate does not know are ignored.
/// - As with [`Machine`], how frames are split across calls does not
///   change them.
pub struct Song {
    machine: Machine,
    score: ScoreLink,
}

impl Song {
    /// Load score, the player and the module as UADE lays them out, and
    /// run score until the player starts output or the song ends.
    ///
    /// Set-up is emulated as fast as the host allows and never heard, as in
    /// UADE, so this can take a while.
    ///
    /// # Errors
    ///
    /// [`BootError`] if the player is not a usable hunk executable or the
    /// files do not fit; no song is made then.
    pub fn boot(
        files: SongFiles<'_>,
        options: &SongOptions,
        companions: impl CompanionFiles + Send + 'static,
    ) -> Result<Self, BootError> {
        let layout = Layout::new(&files)?;
        let mut machine = Machine::new();
        if !layout.load(&mut machine.memory(), &files, options) {
            return Err(BootError::DoesNotFit { needed: layout.end });
        }
        machine.set_output(options.filter, options.panning);
        machine.start(address::SCORE);
        let mut score = ScoreLink::new(Box::new(companions), &options.player_options);
        // Whole frames, rounded up; `as` saturates a huge limit.
        let start_limit =
            (options.start_limit.as_secs_f64() * Machine::FRAMES_PER_SECOND).ceil() as u64;
        for _ in 0..start_limit {
            if score.phase != Phase::Starting {
                break;
            }
            machine.render_frame(&mut score);
        }
        match score.phase {
            Phase::Playing => Ok(Self { machine, score }),
            Phase::Ended(reason) => Err(BootError::NotStarted(reason)),
            Phase::Starting => Err(BootError::NotStarted(EndReason::NeverStarted)),
        }
    }

    /// Fill `frames` with the next stretch of the song and report how much
    /// of it the song played. Frames after the end are silent.
    pub fn render(&mut self, frames: &mut [StereoFrame]) -> Rendered {
        self.render_with_channels(frames, &mut [])
    }

    /// As [`render`](Self::render), also filling `channels` with each
    /// channel's share of the frames, for meters and scopes.
    ///
    /// Entry `n` of `channels` belongs to frame `n`; entries past the
    /// frames, or past the song's end, are zero. Pass a shorter `channels`
    /// to skip the work for the rest.
    pub fn render_with_channels(
        &mut self,
        frames: &mut [StereoFrame],
        channels: &mut [ChannelFrame],
    ) -> Rendered {
        let mut played = 0;
        let mut levels = channels.iter_mut();
        for frame in frames.iter_mut() {
            if self.score.phase != Phase::Playing {
                break;
            }
            // A frame is heard only if the song was still playing when it
            // finished.
            let (sound, shares) = self.machine.render_frame(&mut self.score);
            *frame = sound;
            if let Some(level) = levels.next() {
                *level = shares;
            }
            if self.score.phase == Phase::Playing {
                played += 1;
            }
        }
        if let Some(after_end) = frames.get_mut(played..) {
            after_end.fill(StereoFrame::default());
        }
        if let Some(after_end) = channels.get_mut(played..) {
            after_end.fill(ChannelFrame::default());
        }
        Rendered {
            played,
            status: self.status(),
        }
    }

    /// Where the song is, as the last [`render`](Self::render) left it.
    #[must_use]
    pub fn status(&self) -> Status {
        match self.score.phase {
            Phase::Ended(reason) => Status::Ended(reason),
            // Boot returns only once output has started.
            Phase::Starting | Phase::Playing => Status::Playing,
        }
    }

    /// Paula's channels as the last render left them: cheap enough to
    /// poll for each display update. Idle once the song has ended, as its
    /// output is silent then.
    #[must_use]
    pub fn channels(&self) -> [ChannelState; 4] {
        if self.score.phase == Phase::Playing {
            self.machine.channel_states()
        } else {
            [ChannelState::default(); 4]
        }
    }

    /// The subsongs, once the player has reported them.
    #[must_use]
    pub fn subsongs(&self) -> Option<SubsongRange> {
        self.score.subsongs
    }

    /// Names score has reported so far.
    #[must_use]
    pub fn info(&self) -> &SongInfo {
        &self.score.info
    }
}

/// Where each file goes, decided before anything is written.
struct Layout {
    relocated_player: u32,
    module: u32,
    module_length: u32,
    /// First byte past the module.
    end: u64,
}

impl Layout {
    fn new(files: &SongFiles<'_>) -> Result<Self, BootError> {
        let player_size = hunk::loaded_size(files.player)?;
        let score_room = address::USER_STACK - address::SCORE - USER_STACK_ROOM;
        if files.score.len() > score_room as usize {
            return Err(BootError::ScoreTooLarge {
                length: files.score.len(),
            });
        }
        if files.module.is_some_and(<[u8]>::is_empty) {
            return Err(BootError::EmptyModule);
        }
        let module_length = files.module.map_or(0, <[u8]>::len) as u64;
        let page = |address: u64| address & !PAGE_OFFSET_BITS;
        let relocated_player = page(u64::from(address::PLAYER_FILE) + files.player.len() as u64)
            + u64::from(GAP_AFTER_PLAYER_FILE);
        let module = page(relocated_player + player_size) + u64::from(GAP_AFTER_RELOCATED_PLAYER);
        let end = module + module_length;
        // Everything below `end`, so all fit in 32 bits once `end` fits.
        let does_not_fit = || BootError::DoesNotFit { needed: end };
        if end > u64::from(Machine::CHIP_RAM_BYTES) {
            return Err(does_not_fit());
        }
        let narrow = |value: u64| u32::try_from(value).map_err(|_| does_not_fit());
        Ok(Self {
            relocated_player: narrow(relocated_player)?,
            module: narrow(module)?,
            module_length: narrow(module_length)?,
            end,
        })
    }

    /// Whether everything was written; `new` has checked it all fits.
    fn load(
        &self,
        memory: &mut GuestMemory<'_>,
        files: &SongFiles<'_>,
        options: &SongOptions,
    ) -> bool {
        let files_loaded = memory.copy_in(address::SCORE, files.score)
            && memory.copy_in(address::PLAYER_FILE, files.player)
            && files
                .module
                .is_none_or(|module| memory.copy_in(self.module, module))
            && memory.set_c_string(address::NAME, files.name, NAME_CAPACITY);

        let (set_subsong, subsong) = options.subsong.map_or((0, 0), |subsong| (1, subsong));
        let mailbox = [
            (address::MODULE, self.module),
            (address::MODULE_LENGTH, self.module_length),
            (address::PLAYER, address::PLAYER_FILE),
            (address::RELOCATED_PLAYER, self.relocated_player),
            (address::USER_STACK_POINTER, address::USER_STACK),
            (address::SUPERVISOR_STACK_POINTER, address::SUPERVISOR_STACK),
            (
                address::IGNORE_PLAYER_CHECK,
                u32::from(options.ignore_player_check),
            ),
            (address::SET_SUBSONG, set_subsong),
            (address::SUBSONG, subsong),
            (address::NTSC, 0),
            (address::NAME_POINTER, address::NAME),
            (
                address::SONG_END_ALLOWED,
                u32::from(!options.ignore_player_song_end),
            ),
            (address::HOST_MESSAGE, 0),
        ];
        files_loaded
            && mailbox
                .into_iter()
                .all(|(at, value)| memory.set_long(at, value))
    }
}

/// A message score sends (UADE `src/include/amigamsg.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScoreMessage {
    SongEnd,
    PlayerName,
    ModuleName,
    SubsongInfo,
    CheckFailed,
    Crashed,
    Died,
    FormatName,
    LoadFile,
    ReadFile,
    FileSize,
    GetInfo,
    StartOutput,
    SongEndHelperStep,
}

impl ScoreMessage {
    /// `None` for messages that need no answer here (debug output, timing
    /// hints) or are unknown.
    fn decode(number: u32) -> Option<Self> {
        Some(match number {
            2 => Self::SongEnd,
            3 => Self::PlayerName,
            4 => Self::ModuleName,
            5 => Self::SubsongInfo,
            6 => Self::CheckFailed,
            7 => Self::Crashed,
            8 => Self::Died,
            11 => Self::FormatName,
            12 => Self::LoadFile,
            13 => Self::ReadFile,
            14 => Self::FileSize,
            16 => Self::GetInfo,
            17 => Self::StartOutput,
            24 => Self::SongEndHelperStep,
            _ => return None,
        })
    }
}

/// The only attribute players ask the host for: their options.
const EAGLE_OPTIONS: &str = "eagleoptions";

/// UADE's buffer for player options, terminators included.
const PLAYER_OPTIONS_CAPACITY: usize = 256;

/// GET_INFO's reply for an attribute the host does not know.
const UNKNOWN_ATTRIBUTE: u32 = u32::MAX;

/// FILESIZE's flag for a file that exists.
const FILE_EXISTS: u32 = u32::MAX;

/// How far score has got; `Ended` is final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Playing,
    Ended(EndReason),
}

/// The host's side of the mailbox.
struct ScoreLink {
    phase: Phase,
    /// The player's options as GET_INFO returns them: each zero-terminated.
    player_options: Vec<u8>,
    subsongs: Option<SubsongRange>,
    info: SongInfo,
    companions: Box<dyn CompanionFiles + Send>,
    /// Players read the same file in many small pieces.
    loaded: BTreeMap<String, Option<Vec<u8>>>,
    /// Song positions reported to the song-end helper; one seen twice
    /// means the song looped.
    song_positions: BTreeSet<Vec<u8>>,
}

impl ScoreLink {
    fn new(companions: Box<dyn CompanionFiles + Send>, player_options: &[String]) -> Self {
        // UADE keeps as many options as fit its buffer, skipping the rest.
        let mut encoded = Vec::new();
        for option in player_options {
            if encoded.len() + option.len() < PLAYER_OPTIONS_CAPACITY {
                encoded.extend_from_slice(option.as_bytes());
                encoded.push(0);
            }
        }
        Self {
            phase: Phase::Starting,
            player_options: encoded,
            subsongs: None,
            info: SongInfo::default(),
            companions,
            song_positions: BTreeSet::new(),
            loaded: BTreeMap::new(),
        }
    }

    fn end(&mut self, reason: EndReason) {
        if !matches!(self.phase, Phase::Ended(_)) {
            self.phase = Phase::Ended(reason);
        }
    }

    /// The companion file a file message names (a string pointer in
    /// argument 1).
    fn companion(&mut self, memory: &GuestMemory<'_>) -> Option<&[u8]> {
        let name = memory.c_string(memory.long(address::MESSAGE_ARGUMENT_1), NAME_CAPACITY)?;
        let companions = &mut self.companions;
        self.loaded
            .entry(name)
            .or_insert_with_key(|name| companions.load(CompanionPath::parse(name)?))
            .as_deref()
    }

    fn answer(&mut self, message: ScoreMessage, memory: &mut GuestMemory<'_>) {
        let string_argument = |memory: &GuestMemory<'_>| {
            memory.c_string(address::MESSAGE_ARGUMENT_1, MESSAGE_STRING_CAPACITY)
        };
        match message {
            ScoreMessage::StartOutput => {
                if self.phase == Phase::Starting {
                    self.phase = Phase::Playing;
                }
            }
            ScoreMessage::SongEnd => self.end(EndReason::SongEnd),
            ScoreMessage::CheckFailed => self.end(EndReason::PlayerRejectedModule),
            ScoreMessage::Crashed => self.end(EndReason::Crashed),
            ScoreMessage::Died => self.end(EndReason::PlayerFailed),
            ScoreMessage::SubsongInfo => {
                self.subsongs = Some(subsong_range(
                    memory.long(address::MESSAGE_ARGUMENT_1),
                    memory.long(address::MESSAGE_ARGUMENT_2),
                    memory.long(address::MESSAGE_ARGUMENT_3),
                ));
            }
            ScoreMessage::PlayerName => self.info.player_name = string_argument(memory),
            ScoreMessage::ModuleName => self.info.module_name = string_argument(memory),
            ScoreMessage::FormatName => self.info.format_name = string_argument(memory),
            ScoreMessage::LoadFile => {
                let destination = memory.long(address::MESSAGE_ARGUMENT_2);
                // A missing file gets no reply, as in UADE.
                if let Some(file) = self.companion(memory) {
                    let copied = copy_whole(memory, destination, file);
                    memory.set_long(address::MESSAGE_ARGUMENT_3, copied);
                }
            }
            ScoreMessage::ReadFile => {
                let destination = memory.long(address::MESSAGE_ARGUMENT_2);
                let offset = memory.long(address::MESSAGE_ARGUMENT_3) as usize;
                let length = memory.long(address::MESSAGE_ARGUMENT_4) as usize;
                let piece = self
                    .companion(memory)
                    .and_then(|file| file.get(offset..))
                    .map(|rest| rest.get(..length).unwrap_or(rest));
                let read = piece.map_or(0, |piece| copy_whole(memory, destination, piece));
                memory.set_long(address::MESSAGE_ARGUMENT_5, read);
            }
            ScoreMessage::FileSize => {
                let (size, exists) = match self.companion(memory) {
                    Some(file) => (u32::try_from(file.len()).unwrap_or(u32::MAX), FILE_EXISTS),
                    None => (0, 0),
                };
                memory.set_long(address::MESSAGE_ARGUMENT_2, size);
                memory.set_long(address::MESSAGE_ARGUMENT_3, exists);
            }
            ScoreMessage::GetInfo => {
                // UADE answers only a readable attribute with room to reply
                // into; otherwise score hands the caller its own length.
                let attribute =
                    memory.c_string(memory.long(address::MESSAGE_ARGUMENT_1), NAME_CAPACITY);
                let room =
                    i32::from_be_bytes(memory.long(address::MESSAGE_ARGUMENT_3).to_be_bytes());
                let reply_fits = usize::try_from(room).is_ok_and(|room| {
                    room > 0
                        && memory
                            .bytes(memory.long(address::MESSAGE_ARGUMENT_2), room)
                            .is_some()
                });
                if let Some(attribute) = attribute.filter(|_| reply_fits) {
                    let destination = memory.long(address::MESSAGE_ARGUMENT_2);
                    let options = &self.player_options;
                    let reply_length = attribute
                        .eq_ignore_ascii_case(EAGLE_OPTIONS)
                        .then_some(options)
                        .filter(|options| {
                            usize::try_from(room).is_ok_and(|room| options.len() <= room)
                                && memory.copy_in(destination, options)
                        })
                        .and_then(|options| u32::try_from(options.len()).ok())
                        .unwrap_or(UNKNOWN_ATTRIBUTE);
                    memory.set_long(address::MESSAGE_ARGUMENT_3, reply_length);
                }
            }
            ScoreMessage::SongEndHelperStep => {
                // Score reads the reply slot back as "looped", so it must
                // be answered; an illegal size gets no answer, as in UADE.
                if let Some(looped) = self.song_has_looped(memory) {
                    memory.set_long(address::MESSAGE_ARGUMENT_1, u32::from(looped));
                }
            }
        }
    }

    /// Records the song position the player reports (size at argument 1,
    /// bytes from argument 2); whether it was reported before. Size 0
    /// forgets every position, for the next subsong.
    fn song_has_looped(&mut self, memory: &GuestMemory<'_>) -> Option<bool> {
        let size = usize::try_from(memory.long(address::MESSAGE_ARGUMENT_1))
            .ok()
            .filter(|size| *size <= SONG_POSITION_CAPACITY)?;
        if size == 0 {
            self.song_positions.clear();
        }
        let position = memory.bytes(address::MESSAGE_ARGUMENT_2, size)?;
        if self.song_positions.len() >= SONG_POSITIONS_REMEMBERED {
            return Some(false);
        }
        let seen = self.song_positions.contains(position);
        if !seen {
            self.song_positions.insert(position.to_vec());
        }
        Some(seen)
    }
}

impl Host for ScoreLink {
    fn trap(&mut self, number: u8, memory: &mut GuestMemory<'_>) {
        if number != SCORE_TRAP {
            return;
        }
        if let Some(message) = ScoreMessage::decode(memory.long(address::MESSAGE)) {
            self.answer(message, memory);
        }
    }
}

/// Copy `bytes` to `destination` if they all fit; the count copied (UADE
/// copies nothing rather than part).
fn copy_whole(memory: &mut GuestMemory<'_>, destination: u32, bytes: &[u8]) -> u32 {
    if memory.copy_in(destination, bytes) {
        u32::try_from(bytes.len()).unwrap_or(0)
    } else {
        0
    }
}

/// The range a player reported, repaired as UADE repairs it: some players
/// report a last subsong below the first, or a current one past the last.
fn subsong_range(first: u32, last: u32, current: u32) -> SubsongRange {
    let last = last.max(first).max(current);
    SubsongRange {
        first,
        last,
        current,
    }
}
