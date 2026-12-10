// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! An archive (or one module) in memory: which of its files play, and
//! playing them with the rest as companion files. Pure Rust, so it is
//! tested natively; the wasm layer only wraps it.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use uade::players::Players;
use uade::{
    BootError, CompanionFiles, CompanionPath, DetectedBy, NotDetected, PlayerCatalog, SCORE, Song,
    SongFiles, SongInfo, Status, StereoFrame, SubsongRange,
};

/// eagleplayer.conf's name for modules that carry their own player.
const CUSTOM: &str = "custom";

/// A file of the archive, under a `/`-separated name without volume.
#[derive(Debug)]
struct File {
    name: String,
    data: Vec<u8>,
}

/// A file that plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongEntry {
    /// The file's name in the archive.
    pub path: String,
    /// The eagleplayer that plays it.
    pub player: String,
    /// What chose the player: a name match is a weaker sign than content.
    pub by: DetectedBy,
}

/// Why bytes could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenError(uade::lha::LhaError);

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for OpenError {}

/// Why a song did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayError {
    /// The archive has no file of that name.
    NoSuchFile,
    /// No player takes the file.
    NotDetected(NotDetected),
    /// The player the catalog names is not built in.
    MissingPlayer(String),
    /// The player refused or failed to start.
    Boot(BootError),
}

impl fmt::Display for PlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchFile => f.write_str("no such file in the archive"),
            Self::NotDetected(why) => write!(f, "{why}"),
            Self::MissingPlayer(name) => write!(f, "player {name} is not built in"),
            Self::Boot(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for PlayError {}

/// The files of an LHA archive, or of a single module.
pub struct Archive {
    files: Arc<[File]>,
    players: Players,
    catalog: PlayerCatalog,
}

impl Archive {
    /// `bytes` as an LHA archive if they look like one, else as the single
    /// file `file_name`.
    ///
    /// # Errors
    /// [`OpenError`] when an LHA archive does not unpack.
    pub fn open(bytes: Vec<u8>, file_name: &str) -> Result<Self, OpenError> {
        let mut files: Vec<File> = if is_lha(&bytes) {
            uade::lha::unpack(&bytes)
                .map_err(OpenError)?
                .into_iter()
                .map(|member| File {
                    name: member.name,
                    data: member.data,
                })
                .collect()
        } else {
            vec![File {
                name: file_name.to_owned(),
                data: bytes,
            }]
        };
        localise(&mut files);
        keep_apart(&mut files);
        let players = Players::all();
        let catalog = players.catalog();
        Ok(Self {
            files: files.into(),
            players,
            catalog,
        })
    }

    /// Every file's name, in archive order.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|file| file.name.as_str())
    }

    /// The files a player takes, in archive order; readmes, sample files
    /// and icons drop out.
    pub fn songs(&self) -> Vec<SongEntry> {
        self.files
            .iter()
            .filter(|file| !never_a_song(&file.name))
            .filter_map(|file| {
                let mut companions = self.companions(&file.name);
                let detection = self
                    .catalog
                    .detect_with_companions(&file.data, &file.name, &mut companions)
                    .ok()?;
                Some(SongEntry {
                    path: file.name.clone(),
                    player: detection.player.name().to_owned(),
                    by: detection.by,
                })
            })
            .collect()
    }

    /// Boot the file `path`, at `subsong` or the player's default.
    ///
    /// # Errors
    /// [`PlayError`] when there is no such file, no player, or the player
    /// does not start.
    pub fn play(&self, path: &str, subsong: Option<u32>) -> Result<Playback, PlayError> {
        let file = self
            .files
            .iter()
            .find(|file| file.name == path)
            .ok_or(PlayError::NoSuchFile)?;
        let mut companions = self.companions(path);
        let detection = self
            .catalog
            .detect_with_companions(&file.data, path, &mut companions)
            .map_err(PlayError::NotDetected)?;
        let name = detection.player.name();
        let mut options = detection.player.song_options();
        options.subsong = subsong;
        // A custom module is a player of its own, with no module.
        let custom = name == CUSTOM;
        let player = if custom {
            file.data.as_slice()
        } else {
            self.players
                .get(name)
                .ok_or_else(|| PlayError::MissingPlayer(name.to_owned()))?
                .bytes()
        };
        let files = SongFiles {
            score: SCORE,
            player,
            module: (!custom).then_some(file.data.as_slice()),
            name: path,
        };
        let song = Song::boot(files, &options, companions).map_err(PlayError::Boot)?;
        Ok(Playback {
            song,
            frames: Vec::new(),
        })
    }

    fn companions(&self, module: &str) -> ArchiveCompanions {
        let directory = module
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory);
        ArchiveCompanions {
            files: Arc::clone(&self.files),
            players: self.players.clone(),
            instruments: join(directory, "instruments"),
        }
    }
}

/// A playing song, rendering to Web Audio's float samples.
pub struct Playback {
    song: Song,
    /// Reused between calls.
    frames: Vec<StereoFrame>,
}

impl Playback {
    /// Fill `out`, interleaved left and right in `-1.0..1.0`, with the next
    /// stretch of the song; silence after its end. Whether it still plays.
    pub fn render(&mut self, out: &mut [f32]) -> bool {
        self.frames.clear();
        self.frames.resize(out.len() / 2, StereoFrame::default());
        let rendered = self.song.render(&mut self.frames);
        let (pairs, tail) = out.as_chunks_mut::<2>();
        for (pair, frame) in pairs.iter_mut().zip(&self.frames) {
            *pair = [frame.left, frame.right].map(|level| f32::from(level) / 32768.0);
        }
        // An odd tail has no frame to come from.
        tail.fill(0.0);
        rendered.status == Status::Playing
    }

    /// The names score reported.
    pub fn info(&self) -> &SongInfo {
        self.song.info()
    }

    /// The subsongs the player reported.
    pub fn subsongs(&self) -> Option<SubsongRange> {
        self.song.subsongs()
    }
}

/// The archive's files, as a player asks for them beside its module.
struct ArchiveCompanions {
    files: Arc<[File]>,
    players: Players,
    /// Where `Instruments:` points: beside the module.
    instruments: String,
}

impl ArchiveCompanions {
    fn find(&self, path: &str) -> Option<&File> {
        let path = normalized(path);
        self.files
            .iter()
            .find(|file| file.name.eq_ignore_ascii_case(&path))
    }

    fn in_archive(&self, path: CompanionPath<'_>) -> Option<&File> {
        match path {
            CompanionPath::Module(path) => self.find(path),
            CompanionPath::Instrument(path) => self.find(&join(&self.instruments, path)),
            _ => None,
        }
    }
}

impl CompanionFiles for ArchiveCompanions {
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>> {
        match path {
            CompanionPath::Environment(_) | CompanionPath::Startup(_) => self.players.load(path),
            _ => self.in_archive(path).map(|file| file.data.clone()),
        }
    }

    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        match path {
            CompanionPath::Environment(_) | CompanionPath::Startup(_) => self.players.exists(path),
            _ => self.in_archive(path).is_some(),
        }
    }
}

/// Files whose name matches a player's prefix but that never play:
/// Workbench icons (`AHX.song.info`) and sample files (`hipc.samp`).
fn never_a_song(name: &str) -> bool {
    [".info", ".samp"].iter().any(|suffix| {
        name.len() > suffix.len()
            && name
                .get(name.len() - suffix.len()..)
                .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
    })
}

/// LHA headers carry the method, e.g. `-lh5-`, from their third byte.
fn is_lha(bytes: &[u8]) -> bool {
    matches!(bytes.get(2..7), Some([b'-', b'l', b'h' | b'z', _, b'-']))
}

/// `name` with `/` separators and no volume or leading `/`, as players
/// spell module paths.
fn normalized(name: &str) -> String {
    let local = name.rsplit_once(':').map_or(name, |(_, rest)| rest);
    local.replace('\\', "/").trim_start_matches('/').to_owned()
}

/// Gives files names as players spell them: volumes dropped, unless that
/// would merge two names, in which case every volume becomes a folder. A
/// disk's files then stay together under their own names, so suffixes and
/// companion files still match.
fn localise(files: &mut [File]) {
    let dropped: Vec<String> = files.iter().map(|file| normalized(&file.name)).collect();
    let mut seen = HashSet::new();
    let clash = !dropped
        .iter()
        .all(|name| seen.insert(name.to_ascii_lowercase()));
    for (file, dropped) in files.iter_mut().zip(dropped) {
        file.name = if clash {
            normalized(&file.name.replace(':', "/"))
        } else {
            dropped
        };
    }
}

/// Renames files whose names still equal an earlier one's, ignoring case
/// as lookups do, so a name picks one file: the one listed is the one
/// played. Copies get the first free `~2`, `~3`…; a file really named so
/// keeps its name. A renamed copy may lose its suffix; only names that
/// clash within one volume get here.
fn keep_apart(files: &mut [File]) {
    let originals: HashSet<String> = files
        .iter()
        .map(|file| file.name.to_ascii_lowercase())
        .collect();
    let mut taken = HashSet::new();
    for file in files {
        if taken.insert(file.name.to_ascii_lowercase()) {
            continue;
        }
        let mut copy = 1;
        let name = loop {
            copy += 1;
            let name = format!("{}~{copy}", file.name);
            let key = name.to_ascii_lowercase();
            if !originals.contains(&key) && taken.insert(key) {
                break name;
            }
        };
        file.name = name;
    }
}

fn join(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

#[cfg(test)]
mod tests;
