// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Behaviour of `Song`: booting score with a player and module, and the
//! mailbox score talks to the host through.
//!
//! Most tests boot a hand-encoded stand-in for score that checks what the
//! host put in memory and sends messages the way score does (message
//! number at $200, then `TRAP #5`). One test boots the real score and AHX
//! player.

#[expect(
    dead_code,
    reason = "shared test helpers; each test binary uses a subset"
)]
mod common;

use std::collections::BTreeMap;

use common::{
    Channel, LOUD, Program, SAMPLE_ADDRESS, SQUARE_WAVE, start_looping_sample, uade_file,
};
use proptest::prelude::*;
use uade_core::{
    BootError, ChannelFrame, ChannelState, CompanionFiles, EndReason, Filter, Panning, Song,
    SongFiles, SongInfo, SongOptions, Status, StereoFrame, SubsongRange,
};

/// The mailbox, as UADE's `src/uade.c` and score's source lay it out.
mod mailbox {
    pub(crate) const MODULE: u32 = 0x100;
    pub(crate) const MODULE_LENGTH: u32 = 0x104;
    pub(crate) const PLAYER: u32 = 0x108;
    pub(crate) const RELOCATED_PLAYER: u32 = 0x10C;
    pub(crate) const SET_SUBSONG: u32 = 0x11C;
    pub(crate) const SUBSONG: u32 = 0x120;
    pub(crate) const IGNORE_PLAYER_CHECK: u32 = 0x118;
    pub(crate) const NAME_POINTER: u32 = 0x128;
    pub(crate) const SONG_END_ALLOWED: u32 = 0x12C;
    pub(crate) const MESSAGE: u32 = 0x200;
    pub(crate) const ARGUMENT_1: u32 = 0x204;
    pub(crate) const ARGUMENT_2: u32 = 0x208;
    pub(crate) const ARGUMENT_3: u32 = 0x20C;
    pub(crate) const ARGUMENT_4: u32 = 0x210;
    pub(crate) const ARGUMENT_5: u32 = 0x214;
    pub(crate) const NAME: u32 = 0x400;
}

/// Score's message numbers (UADE `src/include/amigamsg.h`).
mod message {
    pub(crate) const SONG_END: u32 = 2;
    pub(crate) const PLAYER_NAME: u32 = 3;
    pub(crate) const SUBSONG_INFO: u32 = 5;
    pub(crate) const MODULE_NAME: u32 = 4;
    pub(crate) const CHECK_FAILED: u32 = 6;
    pub(crate) const CRASHED: u32 = 7;
    pub(crate) const PLAYER_FAILED: u32 = 8;
    pub(crate) const FORMAT_NAME: u32 = 11;
    pub(crate) const LOAD_FILE: u32 = 12;
    pub(crate) const READ_FILE: u32 = 13;
    pub(crate) const FILE_SIZE: u32 = 14;
    pub(crate) const GET_INFO: u32 = 16;
    pub(crate) const START_OUTPUT: u32 = 17;
    pub(crate) const SONG_END_HELPER_STEP: u32 = 24;
}

/// Where the stand-in score keeps strings and receives files.
const SCRATCH: u32 = 0x3000;
const FILE_DESTINATION: u32 = 0x5000;

/// A hunk header whose hunks are `sizes_in_longs` long; nothing follows
/// it, as the stand-in score never relocates the player.
fn hunk_player(sizes_in_longs: &[u32]) -> Vec<u8> {
    let count = sizes_in_longs.len() as u32;
    [0x3F3, 0, count, 0, count.saturating_sub(1)]
        .into_iter()
        .chain(sizes_in_longs.iter().copied())
        .flat_map(u32::to_be_bytes)
        .collect()
}

/// A small player: two hunks, 0x440 bytes once loaded. The file itself is
/// 7 longwords long.
fn small_player() -> Vec<u8> {
    hunk_player(&[0x100, 0x10])
}

/// `TRAP #5`'s vector, and where the stand-in score's handler (a bare
/// `rte`, like score's) goes.
const TRAP_5_VECTOR: u32 = 0x94;
const TRAP_HANDLER: u32 = 0x2F00;

/// How every stand-in score begins: install the trap handler.
fn stand_in_score() -> Program {
    Program::new()
        .store_bytes(
            &Program::new().return_from_exception().bytes(),
            TRAP_HANDLER,
        )
        .move_long_to_absolute(TRAP_HANDLER, TRAP_5_VECTOR)
}

/// `move.l #number,$200 / trap #5`: send score's message `number`.
fn send(program: Program, number: u32) -> Program {
    program
        .move_long_to_absolute(number, mailbox::MESSAGE)
        .trap(5)
}

/// The stand-in score ends by starting output and a tone that only plays
/// if every check before it passed.
fn then_play(program: Program) -> Program {
    start_tone(send(program, message::START_OUTPUT)).branch_to_self()
}

/// A loud looping tone on channel 0.
fn start_tone(program: Program) -> Program {
    let program = program.store_bytes(&SQUARE_WAVE, SAMPLE_ADDRESS);
    start_looping_sample(program, Channel::Zero, LOUD)
}

/// Boots with default options and no companion files.
fn boot_files(
    score: &[u8],
    player: &[u8],
    module: Option<&[u8]>,
    name: &str,
) -> Result<Song, BootError> {
    Song::boot(
        SongFiles {
            score,
            player,
            module,
            name,
        },
        &SongOptions::default(),
        (),
    )
}

fn boot(
    score: &Program,
    module: Option<&[u8]>,
    options: &SongOptions,
    companions: impl CompanionFiles + Send + 'static,
) -> Result<Song, BootError> {
    let score = score.bytes();
    let player = small_player();
    Song::boot(
        SongFiles {
            score: &score,
            player: &player,
            module,
            name: "AB",
        },
        options,
        companions,
    )
}

fn boot_plain(score: &Program) -> Result<Song, BootError> {
    boot(score, Some(&[0; 16]), &SongOptions::default(), ())
}

/// Render `count` frames; the status after them.
fn render(song: &mut Song, count: usize) -> (Vec<StereoFrame>, Status) {
    let mut frames = vec![StereoFrame::default(); count];
    let status = song.render(&mut frames).status;
    (frames, status)
}

/// Render `count` frames with each channel's share of them.
fn render_channels(song: &mut Song, count: usize) -> (Vec<StereoFrame>, Vec<ChannelFrame>) {
    let mut frames = vec![StereoFrame::default(); count];
    let mut channels = vec![ChannelFrame::default(); count];
    song.render_with_channels(&mut frames, &mut channels);
    (frames, channels)
}

fn has_sound(frames: &[StereoFrame]) -> bool {
    frames.iter().any(|frame| *frame != StereoFrame::default())
}

/// Whether a booted stand-in score reaches its tone.
fn plays(song: &mut Song) -> bool {
    let (frames, _) = render(song, 2000);
    has_sound(&frames)
}

fn boot_error(player: &[u8]) -> Option<BootError> {
    let score = then_play(stand_in_score()).bytes();
    boot_files(&score, player, None, "").err()
}

// Players render on an audio thread, away from where they were booted.
#[test]
fn song_can_move_between_threads() {
    fn sendable<T: Send>() {}
    sendable::<Song>();
}

// Invariant: boot refuses an unusable player instead of making a song.
#[test]
fn boot_rejects_unusable_players() {
    assert_eq!(
        boot_error(b"not a hunk file"),
        Some(BootError::PlayerNotHunkFile)
    );
    assert_eq!(boot_error(&[]), Some(BootError::TruncatedPlayer));
    let header = small_player();
    let cut = header.get(..header.len() - 4).unwrap_or_default();
    assert_eq!(boot_error(cut), Some(BootError::TruncatedPlayer));
    assert_eq!(boot_error(&hunk_player(&[])), Some(BootError::EmptyPlayer));
    assert_eq!(
        boot_error(&hunk_player(&[0, 0])),
        Some(BootError::EmptyPlayer)
    );
    let mut with_libraries = small_player();
    if let Some(byte) = with_libraries.get_mut(7) {
        *byte = 1;
    }
    assert_eq!(
        boot_error(&with_libraries),
        Some(BootError::PlayerHasResidentLibraries)
    );
}

#[test]
fn boot_rejects_files_too_large_for_chip_ram() {
    // 0x00FF_FFFF longwords: the largest hunk a size entry can state.
    let huge = hunk_player(&[0x00FF_FFFF, 0x00FF_FFFF]);
    assert!(matches!(
        boot_error(&huge),
        Some(BootError::DoesNotFit { .. })
    ));
    let result = boot_files(&[0; 0x8000], &small_player(), None, "");
    assert_eq!(
        result.err(),
        Some(BootError::ScoreTooLarge { length: 0x8000 })
    );
}

// The size table's top byte holds memory flags, not size: a chip-memory
// hunk of 0x100 longwords still takes 0x400 bytes.
#[test]
fn hunk_memory_flags_do_not_count_as_size() -> Result<(), BootError> {
    let score =
        then_play(stand_in_score().park_unless_long_equals(0xF000, mailbox::MODULE)).bytes();
    let player = hunk_player(&[0x4000_0100, 0x10]);
    let mut song = boot_files(&score, &player, Some(&[0; 16]), "")?;
    assert!(plays(&mut song), "module not placed after 0x440 bytes");
    Ok(())
}

// Score finds everything where UADE puts it: the player file at $9000,
// relocated to the 4 KiB page its file ends in plus $4000, the module to
// the page its hunks end in plus $2000, and the name at $400.
#[test]
fn mailbox_describes_the_layout() -> Result<(), BootError> {
    // Player file: 28 bytes at $9000, so relocation goes to $D000; its
    // hunks take $440 bytes, so the module goes to $F000.
    let score = then_play(
        stand_in_score()
            .park_unless_long_equals(0xF000, mailbox::MODULE)
            .park_unless_long_equals(16, mailbox::MODULE_LENGTH)
            .park_unless_long_equals(0x9000, mailbox::PLAYER)
            .park_unless_long_equals(0xD000, mailbox::RELOCATED_PLAYER)
            .park_unless_long_equals(mailbox::NAME, mailbox::NAME_POINTER)
            .park_unless_long_equals(u32::from_be_bytes(*b"AB\0\0"), mailbox::NAME)
            .park_unless_long_equals(0x1122_3344, 0xF000)
            .park_unless_long_equals(0, mailbox::SET_SUBSONG)
            .park_unless_long_equals(0, mailbox::IGNORE_PLAYER_CHECK)
            .park_unless_long_equals(1, mailbox::SONG_END_ALLOWED),
    );
    let module = [0x11, 0x22, 0x33, 0x44, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut song = boot(&score, Some(&module), &SongOptions::default(), ())?;
    assert!(plays(&mut song), "a mailbox value was wrong");
    Ok(())
}

#[test]
fn chosen_subsong_is_in_the_mailbox() -> Result<(), BootError> {
    let score = then_play(
        stand_in_score()
            .park_unless_long_equals(1, mailbox::SET_SUBSONG)
            .park_unless_long_equals(3, mailbox::SUBSONG),
    );
    let options = SongOptions {
        subsong: Some(3),
        ..SongOptions::default()
    };
    let mut song = boot(&score, Some(&[0; 16]), &options, ())?;
    assert!(plays(&mut song));
    Ok(())
}

// Invariant: what the machine does before START_OUTPUT is never heard;
// boot runs through it, so the song begins with the player's output.
#[test]
fn boot_runs_until_output_starts() -> Result<(), BootError> {
    // Silent set-up runs past a frame boundary (line 100 of the next frame),
    // then a tone and START_OUTPUT.
    let program = stand_in_score().wait_for_line(200).wait_for_line(100);
    let score = send(start_tone(program), message::START_OUTPUT).branch_to_self();
    let mut song = boot_plain(&score)?;
    assert_eq!(song.status(), Status::Playing);
    let (first, _) = render(&mut song, 100);
    assert!(has_sound(&first), "song began before output started");
    Ok(())
}

// A player that never starts output fails boot rather than hang it.
#[test]
fn player_that_never_starts_fails_boot() {
    let options = SongOptions {
        start_limit: std::time::Duration::from_millis(100),
        ..SongOptions::default()
    };
    let result = boot(&stand_in_score().branch_to_self(), None, &options, ());
    assert_eq!(
        result.err(),
        Some(BootError::NotStarted(EndReason::NeverStarted))
    );
}

// The limit is emulated time: output starting at line 200 of the first
// frame (12.8 ms in) beats a 20 ms limit but not a 10 ms one.
#[test]
fn start_limit_counts_emulated_time() -> Result<(), BootError> {
    let score = send(stand_in_score().wait_for_line(200), message::START_OUTPUT).branch_to_self();
    let started = |milliseconds| {
        let options = SongOptions {
            start_limit: std::time::Duration::from_millis(milliseconds),
            ..SongOptions::default()
        };
        boot(&score, None, &options, ()).map(|song| song.status())
    };
    assert_eq!(
        started(10),
        Err(BootError::NotStarted(EndReason::NeverStarted))
    );
    assert_eq!(started(20)?, Status::Playing);
    Ok(())
}

// Eagleplayer.conf options reach score: `ignore_player_check` forces the
// player past its module check, `broken_song_end` stops trusting its end.
#[test]
fn player_flags_are_in_the_mailbox() -> Result<(), BootError> {
    let score = then_play(
        stand_in_score()
            .park_unless_long_equals(1, mailbox::IGNORE_PLAYER_CHECK)
            .park_unless_long_equals(0, mailbox::SONG_END_ALLOWED),
    );
    let options = SongOptions {
        ignore_player_check: true,
        ignore_player_song_end: true,
        ..SongOptions::default()
    };
    let mut song = boot(&score, Some(&[0; 16]), &options, ())?;
    assert!(plays(&mut song));
    Ok(())
}

// `epopt=` options are the player's answer to GET_INFO "EagleOptions":
// each zero-terminated, all of them or (without room) none.
#[test]
fn player_options_answer_eagle_options() -> Result<(), BootError> {
    let options = SongOptions {
        player_options: vec!["type:st24".to_owned(), "x".to_owned()],
        ..SongOptions::default()
    };
    let answered = get_info(b"EagleOptions\0", FILE_DESTINATION, 64, 12)
        .park_unless_long_equals(u32::from_be_bytes(*b"type"), FILE_DESTINATION)
        .park_unless_long_equals(u32::from_be_bytes(*b"st24"), FILE_DESTINATION + 5)
        .park_unless_long_equals(u32::from_be_bytes(*b"\0x\0\0"), FILE_DESTINATION + 9);
    let mut song = boot(&then_play(answered), Some(&[0; 16]), &options, ())?;
    assert!(plays(&mut song));

    let no_room = get_info(b"EagleOptions\0", FILE_DESTINATION, 11, u32::MAX);
    let mut song = boot(&then_play(no_room), Some(&[0; 16]), &options, ())?;
    assert!(plays(&mut song));
    Ok(())
}

// Invariant: an ended song stays ended and silent.
#[test]
fn song_end_silences_for_good() -> Result<(), BootError> {
    // Play, report the end, then try to start output again.
    let program = start_tone(send(stand_in_score(), message::START_OUTPUT))
        .wait_for_line(200)
        .wait_for_line(100);
    let program = send(program, message::SONG_END);
    let score = send(program, message::START_OUTPUT).branch_to_self();
    let mut song = boot_plain(&score)?;

    let (_, status) = render(&mut song, 3 * 312 * 227 / 80);
    assert_eq!(status, Status::Ended(EndReason::SongEnd));
    let (after, status) = render(&mut song, 1000);
    assert!(!has_sound(&after));
    assert_eq!(status, Status::Ended(EndReason::SongEnd));
    Ok(())
}

// The frames before the end are the song; those after are silence, so a
// front-end can cut there without guessing from the samples.
#[test]
fn render_reports_how_much_the_song_played() -> Result<(), BootError> {
    let program = start_tone(send(stand_in_score(), message::START_OUTPUT)).wait_for_line(200);
    let score = send(program, message::SONG_END).branch_to_self();
    let mut song = boot_plain(&score)?;

    let mut frames = vec![StereoFrame::default(); 2 * 312 * 227 / 80];
    let rendered = song.render(&mut frames);
    assert_eq!(rendered.status, Status::Ended(EndReason::SongEnd));
    assert!(rendered.played > 0 && rendered.played < frames.len());
    assert!(has_sound(&frames[..rendered.played]));
    assert!(!has_sound(&frames[rendered.played..]));
    assert_eq!(song.render(&mut frames).played, 0);
    Ok(())
}

/// CIA-A port A, whose bit 1 low turns the LED filter on.
const CIA_A_PORT_A: u32 = 0xBF_E001;

/// The test tone through `filter` and `panning`, after `setup` ran.
fn tone_through(setup: Program, filter: Filter, panning: Panning) -> Vec<StereoFrame> {
    let options = SongOptions {
        filter,
        panning,
        ..SongOptions::default()
    };
    let score = then_play(setup);
    boot(&score, Some(&[0; 16]), &options, ())
        .map(|mut song| render(&mut song, 4000).0)
        .unwrap_or_default()
}

fn energy(frames: &[StereoFrame]) -> f64 {
    frames
        .iter()
        .map(|frame| f64::from(frame.left).powi(2) + f64::from(frame.right).powi(2))
        .sum()
}

fn raw_tone(setup: Program) -> Vec<StereoFrame> {
    tone_through(setup, Filter::Off, Panning::HARD_STEREO)
}

// Songs get UADE's sound unless asked otherwise.
#[test]
fn songs_default_to_uade_filter_and_panning() {
    let options = SongOptions::default();
    assert_eq!(options.filter, Filter::A500);
    assert_eq!(options.panning, Panning::UADE_DEFAULT);
}

// The A500's fixed filter takes the edge off the square wave's harmonics.
#[test]
fn a500_filter_darkens_the_tone() {
    let raw = raw_tone(stand_in_score());
    assert!(has_sound(&raw));
    let filtered = tone_through(stand_in_score(), Filter::A500, Panning::HARD_STEREO);
    assert!(energy(&filtered) < 0.95 * energy(&raw));
}

// Without the LED, the A1200 passes Paula's output unchanged.
#[test]
fn a1200_without_led_is_unfiltered() {
    let raw = raw_tone(stand_in_score());
    assert!(has_sound(&raw));
    assert_eq!(
        tone_through(stand_in_score(), Filter::A1200, Panning::HARD_STEREO),
        raw
    );
}

// The LED filter is on while CIA-A port A bit 1 is low, as the song sets it.
#[test]
fn led_filter_follows_cia_port_a() {
    let led = |value| stand_in_score().move_byte_to_absolute(value, CIA_A_PORT_A);
    let raw = raw_tone(stand_in_score());
    let led_on = tone_through(led(0xFC), Filter::A1200, Panning::HARD_STEREO);
    assert!(energy(&led_on) < 0.95 * energy(&raw));
    let led_off = tone_through(led(0xFE), Filter::A1200, Panning::HARD_STEREO);
    assert_eq!(led_off, raw);
    // Only CIA-A's port A drives the LED, not CIA-B's.
    let cia_b = stand_in_score().move_byte_to_absolute(0xFC, 0xBF_D000);
    assert_eq!(
        tone_through(cia_b, Filter::A1200, Panning::HARD_STEREO),
        raw
    );
    // A RESET instruction leaves the LED as it was, as in UADE.
    let after_reset = tone_through(
        led(0xFC).reset_devices(),
        Filter::A1200,
        Panning::HARD_STEREO,
    );
    // (RESET takes time, so the tone starts later: compare loudness.)
    assert!(energy(&after_reset) < 0.95 * energy(&raw_tone(stand_in_score().reset_devices())));
    // The raw tone itself is the same whatever the LED does.
    assert_eq!(
        tone_through(led(0xFC), Filter::Off, Panning::HARD_STEREO),
        raw
    );
}

// Through a song, each side moves 89/256 of the way to the other, as UADE's
// integer panning does at 0.7.
#[test]
fn panning_mixes_as_uade_does() {
    let raw = raw_tone(stand_in_score());
    let panned = tone_through(stand_in_score(), Filter::Off, Panning::UADE_DEFAULT);
    assert!(has_sound(&raw));
    for (raw, panned) in raw.iter().zip(&panned) {
        let (left, right) = (i32::from(raw.left), i32::from(raw.right));
        let shift = (right - left) * 89;
        let expected_left = (left * 256 + shift) >> 8;
        let expected_right = (right * 256 - shift) >> 8;
        assert!((i32::from(panned.left) - expected_left).abs() <= 1);
        assert!((i32::from(panned.right) - expected_right).abs() <= 1);
    }
}

// Before output starts, a failure is a boot error; after, it ends the song.
#[test]
fn failures_end_the_song() -> Result<(), BootError> {
    for (failure, reason) in [
        (message::CHECK_FAILED, EndReason::PlayerRejectedModule),
        (message::CRASHED, EndReason::Crashed),
        (message::PLAYER_FAILED, EndReason::PlayerFailed),
    ] {
        let early = send(stand_in_score(), failure).branch_to_self();
        assert_eq!(
            boot_plain(&early).err(),
            Some(BootError::NotStarted(reason))
        );
        let playing = start_tone(send(stand_in_score(), message::START_OUTPUT)).wait_for_line(200);
        let mut song = boot_plain(&send(playing, failure).branch_to_self())?;
        let (_, status) = render(&mut song, 2 * 312 * 227 / 80);
        assert_eq!(status, Status::Ended(reason));
    }
    Ok(())
}

// Invariant: unknown messages are ignored.
#[test]
fn unknown_message_is_ignored() -> Result<(), BootError> {
    let score = then_play(send(stand_in_score(), 99));
    let mut song = boot_plain(&score)?;
    assert!(plays(&mut song));
    Ok(())
}

// Some players report a last subsong below the first, or a current one
// past the last; UADE widens the range to include them.
#[test]
fn reported_subsongs_are_repaired() -> Result<(), BootError> {
    let program = stand_in_score()
        .move_long_to_absolute(1, mailbox::ARGUMENT_1)
        .move_long_to_absolute(0, mailbox::ARGUMENT_2)
        .move_long_to_absolute(3, mailbox::ARGUMENT_3);
    let score = then_play(send(program, message::SUBSONG_INFO));
    let song = boot_plain(&score)?;
    assert_eq!(
        song.subsongs(),
        Some(SubsongRange {
            first: 1,
            last: 3,
            current: 3
        })
    );
    Ok(())
}

#[test]
fn names_are_reported() -> Result<(), BootError> {
    let mut program = stand_in_score();
    let names: [(&[u8], u32); 3] = [
        (b"AHX\0", message::PLAYER_NAME),
        (b"Tune\0", message::MODULE_NAME),
        (b"Abyss\0", message::FORMAT_NAME),
    ];
    for (name, number) in names {
        program = send(program.store_bytes(name, mailbox::ARGUMENT_1), number);
    }
    let mut song = boot_plain(&then_play(program))?;
    render(&mut song, 100);
    assert_eq!(
        song.info(),
        &SongInfo {
            player_name: Some("AHX".to_owned()),
            module_name: Some("Tune".to_owned()),
            format_name: Some("Abyss".to_owned()),
        }
    );
    Ok(())
}

const COMPANION_NAME: &[u8] = b"ENV:waves\0";

fn companions() -> BTreeMap<String, Vec<u8>> {
    let contents: Vec<u8> = (1..=0x40).collect();
    BTreeMap::from([("ENV:waves".to_owned(), contents)])
}

/// Ask score's question about the companion file: its name at `SCRATCH`.
fn ask_about_companion(name: &[u8], message: u32, arguments: &[(u32, u32)]) -> Program {
    let mut program = stand_in_score()
        .store_bytes(name, SCRATCH)
        .move_long_to_absolute(SCRATCH, mailbox::ARGUMENT_1);
    for (address, value) in arguments {
        program = program.move_long_to_absolute(*value, *address);
    }
    send(program, message)
}

// UADE copies names into 256-byte buffers: a name without a terminator
// there is cut, not lost.
#[test]
fn long_names_are_cut_as_uade_cuts_them() -> Result<(), BootError> {
    let program = stand_in_score().store_bytes(&[b'A'; 300], mailbox::ARGUMENT_1);
    let score = then_play(send(program, message::PLAYER_NAME));
    let mut song = boot_plain(&score)?;
    render(&mut song, 100);
    assert_eq!(song.info().player_name, Some("A".repeat(255)));
    Ok(())
}

// Players build companion names from the module name; one outside ASCII
// must come back to the host as it went in.
#[test]
fn module_name_reaches_companion_lookup_intact() -> Result<(), BootError> {
    let name = "smpl.Müller-Łódź";
    let program = stand_in_score().move_long_to_absolute(mailbox::NAME, mailbox::ARGUMENT_1);
    let score = then_play(
        send(program, message::FILE_SIZE).park_unless_long_equals(3, mailbox::ARGUMENT_2),
    )
    .bytes();
    let player = small_player();
    let companions = BTreeMap::from([(name.to_owned(), vec![1, 2, 3])]);
    let mut song = Song::boot(
        SongFiles {
            score: &score,
            player: &player,
            module: Some(&[0; 16]),
            name,
        },
        &SongOptions::default(),
        companions,
    )?;
    assert!(plays(&mut song));
    Ok(())
}

#[test]
fn empty_module_is_rejected() {
    let score = then_play(stand_in_score());
    let result = boot(&score, Some(&[]), &SongOptions::default(), ());
    assert!(matches!(result, Err(BootError::EmptyModule)));
}

// UADE keeps 4 KiB between score's end and the user stack top ($8500).
#[test]
fn score_leaves_room_for_the_user_stack() {
    let boot_score = |length: usize| {
        let mut score = then_play(stand_in_score()).bytes();
        score.resize(length, 0);
        boot_files(&score, &small_player(), None, "").err()
    };
    assert_eq!(boot_score(0x6500), None);
    assert!(matches!(
        boot_score(0x6501),
        Some(BootError::ScoreTooLarge { length: 0x6501 })
    ));
}

// Invariant: a reply is in memory when score's handler returns.
#[test]
fn file_size_reply_is_visible_after_the_trap() -> Result<(), BootError> {
    let score = then_play(
        ask_about_companion(COMPANION_NAME, message::FILE_SIZE, &[])
            .park_unless_long_equals(0x40, mailbox::ARGUMENT_2)
            .park_unless_long_equals(u32::MAX, mailbox::ARGUMENT_3),
    );
    let mut song = boot(&score, None, &SongOptions::default(), companions())?;
    assert!(plays(&mut song));
    Ok(())
}

/// Reports a 4-byte song position to score's song-end helper (size 0
/// forgets the positions seen) and parks unless the reply, "the song has
/// looped", is `looped`.
fn song_position(program: Program, size: u32, position: u32, looped: bool) -> Program {
    let program = program
        .move_long_to_absolute(size, mailbox::ARGUMENT_1)
        .move_long_to_absolute(position, mailbox::ARGUMENT_2);
    send(program, message::SONG_END_HELPER_STEP)
        .park_unless_long_equals(u32::from(looped), mailbox::ARGUMENT_1)
}

// Players detect a loop by reporting each position; the host answers
// whether it was seen before. No answer would leave the size in the reply
// slot, which score reads as "looped" (score.s: song_end_helper_step).
#[test]
fn song_end_helper_reports_repeated_positions() -> Result<(), BootError> {
    let program = song_position(stand_in_score(), 4, 0xA, false);
    let program = song_position(program, 4, 0xB, false);
    let program = song_position(program, 4, 0xA, true);
    let program = song_position(program, 0, 0, false);
    let program = song_position(program, 4, 0xA, false);
    let mut song = boot(&then_play(program), None, &SongOptions::default(), ())?;
    assert!(plays(&mut song));
    Ok(())
}

// Without companion files, every file a player asks for is missing.
#[test]
fn no_companions_means_every_file_is_missing() -> Result<(), BootError> {
    let score = then_play(
        ask_about_companion(COMPANION_NAME, message::FILE_SIZE, &[])
            .park_unless_long_equals(0, mailbox::ARGUMENT_3),
    );
    let mut song = boot(&score, None, &SongOptions::default(), ())?;
    assert!(plays(&mut song));
    Ok(())
}

#[test]
fn boot_errors_explain_themselves() {
    assert_eq!(
        BootError::PlayerNotHunkFile.to_string(),
        "the player is not a hunk executable"
    );
    assert_eq!(
        BootError::DoesNotFit { needed: 9 << 20 }.to_string(),
        "player and module need 9437184 bytes; chip RAM has 8388608"
    );
    assert_eq!(
        BootError::NotStarted(EndReason::PlayerRejectedModule).to_string(),
        "the player does not recognise the module"
    );
}

// Invariant: a missing companion file is reported, not fatal.
#[test]
fn missing_companion_file_reports_not_found() -> Result<(), BootError> {
    let score = then_play(
        ask_about_companion(
            b"ENV:missing\0",
            message::FILE_SIZE,
            &[(mailbox::ARGUMENT_2, 0x1234), (mailbox::ARGUMENT_3, 0x1234)],
        )
        .park_unless_long_equals(0, mailbox::ARGUMENT_2)
        .park_unless_long_equals(0, mailbox::ARGUMENT_3),
    );
    let mut song = boot(&score, None, &SongOptions::default(), companions())?;
    assert!(plays(&mut song));
    Ok(())
}

#[test]
fn load_file_copies_the_whole_companion() -> Result<(), BootError> {
    let score = then_play(
        ask_about_companion(
            COMPANION_NAME,
            message::LOAD_FILE,
            &[(mailbox::ARGUMENT_2, FILE_DESTINATION)],
        )
        .park_unless_long_equals(0x40, mailbox::ARGUMENT_3)
        .park_unless_long_equals(0x0102_0304, FILE_DESTINATION)
        .park_unless_long_equals(0x3D3E_3F40, FILE_DESTINATION + 0x3C),
    );
    let mut song = boot(&score, None, &SongOptions::default(), companions())?;
    assert!(plays(&mut song));
    Ok(())
}

// Reading past the end copies what is there.
#[test]
fn read_file_copies_a_piece_at_an_offset() -> Result<(), BootError> {
    let score = then_play(
        ask_about_companion(
            COMPANION_NAME,
            message::READ_FILE,
            &[
                (mailbox::ARGUMENT_2, FILE_DESTINATION),
                (mailbox::ARGUMENT_3, 0x3C),
                (mailbox::ARGUMENT_4, 0x100),
            ],
        )
        .park_unless_long_equals(4, mailbox::ARGUMENT_5)
        .park_unless_long_equals(0x3D3E_3F40, FILE_DESTINATION),
    );
    let mut song = boot(&score, None, &SongOptions::default(), companions())?;
    assert!(plays(&mut song));
    Ok(())
}

proptest! {
    // Invariant: boot never panics, whatever the files; a song it makes
    // renders.
    #[test]
    fn boot_never_panics(
        player in prop::collection::vec(any::<u8>(), 0..64),
        header_counts in prop::collection::vec(0u32..4, 0..4),
        module in prop::option::of(prop::collection::vec(any::<u8>(), 0..64)),
    ) {
        let score = then_play(stand_in_score()).bytes();
        let mut player_file = hunk_player(&header_counts);
        player_file.extend(player);
        for candidate in [&player_file[..], &player_file[..player_file.len() / 2]] {
            if let Ok(mut song) = boot_files(&score, candidate, module.as_deref(), "x") {
                render(&mut song, 10);
            }
        }
    }

    // Invariant: how frames are split across calls does not change them,
    // including where output starts.
    #[test]
    fn song_render_is_chunking_invariant(chunks in prop::collection::vec(1usize..200, 1..10)) {
        let program = start_tone(stand_in_score()).wait_for_line(100);
        let score = send(program, message::START_OUTPUT).branch_to_self();
        let fail = |error: BootError| TestCaseError::fail(error.to_string());

        let mut whole = boot_plain(&score).map_err(fail)?;
        let (expected, _) = render(&mut whole, chunks.iter().sum());
        let mut chunked = boot_plain(&score).map_err(fail)?;
        let actual: Vec<StereoFrame> = chunks
            .iter()
            .flat_map(|&length| render(&mut chunked, length).0)
            .collect();
        prop_assert_eq!(actual, expected);

        let mut whole = boot_plain(&score).map_err(fail)?;
        let (_, expected) = render_channels(&mut whole, chunks.iter().sum());
        let mut chunked = boot_plain(&score).map_err(fail)?;
        let actual: Vec<ChannelFrame> = chunks
            .into_iter()
            .flat_map(|length| render_channels(&mut chunked, length).1)
            .collect();
        prop_assert_eq!(actual, expected);
    }
}

// The real score boots the AHX player. AHX builds its filter tables for
// many emulated seconds before it starts output; boot runs through that,
// as UADE does, and the song's first seconds are audible.
#[test]
fn real_score_plays_ahx_song() -> Result<(), Box<dyn std::error::Error>> {
    const FRAMES_PER_SECOND: usize = 44_336;
    let score = uade_file("amigasrc/score/score")?;
    let player = uade_file("players/AbyssHighestExperience")?;
    let module = uade_file("songs/AHX.Cruisin")?;
    let mut song = Song::boot(
        SongFiles {
            score: &score,
            player: &player,
            module: Some(&module),
            name: "AHX.Cruisin",
        },
        &SongOptions::default(),
        (),
    )?;

    assert_eq!(song.status(), Status::Playing, "info: {:?}", song.info());
    let (frames, status) = render(&mut song, 2 * FRAMES_PER_SECOND);
    assert_eq!(status, Status::Playing);
    assert!(has_sound(&frames));
    assert!(song.subsongs().is_some());
    assert_eq!(song.info().player_name.as_deref(), Some("AHX v2"));
    assert_eq!(song.info().module_name.as_deref(), Some("Cruisin"));
    Ok(())
}

/// Asks GET_INFO about `attribute` with `room` bytes at `destination` to
/// reply into, and parks unless the reply length is `reply`.
fn get_info(attribute: &[u8], destination: u32, room: u32, reply: u32) -> Program {
    let program = stand_in_score()
        .store_bytes(attribute, SCRATCH)
        .move_long_to_absolute(SCRATCH, mailbox::ARGUMENT_1)
        .move_long_to_absolute(destination, mailbox::ARGUMENT_2)
        .move_long_to_absolute(room, mailbox::ARGUMENT_3);
    send(program, message::GET_INFO).park_unless_long_equals(reply, mailbox::ARGUMENT_3)
}

// Players ask for their options; with none set the reply is empty, and
// any other attribute is unknown (-1).
#[test]
fn get_info_answers_only_eagle_options() -> Result<(), BootError> {
    for (attribute, reply) in [(&b"EagleOptions\0"[..], 0), (b"other\0", u32::MAX)] {
        let mut song = boot_plain(&then_play(get_info(attribute, FILE_DESTINATION, 16, reply)))?;
        assert!(plays(&mut song));
    }
    Ok(())
}

// UADE answers GET_INFO only with room to reply into (uade.c: `len <= 0`
// breaks out); score then hands the caller its own length back.
#[test]
fn get_info_without_room_gets_no_reply() -> Result<(), BootError> {
    // An unknown attribute would be answered -1; the room is left as is.
    let past_chip_ram = 0x00FF_FFF0;
    for (destination, room) in [(FILE_DESTINATION, 0), (past_chip_ram, 16)] {
        let mut song = boot_plain(&then_play(get_info(b"other\0", destination, room, room)))?;
        assert!(
            plays(&mut song),
            "GET_INFO replied into {room} bytes at {destination:#x}"
        );
    }
    Ok(())
}

// Invariant: a layout past chip RAM is refused however large, including
// hunk totals past 2 GiB that a 31-bit page mask would wrap.
#[test]
fn players_past_two_gib_are_rejected() {
    let mut sizes = vec![0x00FF_FFFF; 32];
    sizes.push(0x120);
    let score = then_play(stand_in_score()).bytes();
    let result = boot_files(&score, &hunk_player(&sizes), Some(&[0; 16]), "x");
    assert!(
        matches!(result, Err(BootError::DoesNotFit { .. })),
        "player needing 0x8000_0400 bytes booted"
    );
}

/// Output started, then `setup`, then the square wave looping on each of
/// `channels` at its volume.
fn channels_score(setup: Program, channels: &[(Channel, u16)]) -> Program {
    let program = setup.store_bytes(&SQUARE_WAVE, SAMPLE_ADDRESS);
    channels
        .iter()
        .fold(program, |program, &(channel, volume)| {
            start_looping_sample(program, channel, volume)
        })
        .branch_to_self()
}

fn started(setup: Program) -> Program {
    send(setup, message::START_OUTPUT)
}

fn raw_options() -> SongOptions {
    SongOptions {
        filter: Filter::Off,
        panning: Panning::HARD_STEREO,
        ..SongOptions::default()
    }
}

/// A level as the mix rounds it into a sample.
fn sample_of(level: f32) -> i16 {
    (level * 32768.0).round() as i16
}

// Invariant: unfiltered and unpanned, each side is the sum of its channels'
// levels, so meters and scopes show what is heard.
#[test]
fn channel_levels_add_up_to_the_mix() -> Result<(), BootError> {
    let score = channels_score(
        started(stand_in_score()),
        &[
            (Channel::Zero, LOUD),
            (Channel::One, 40),
            (Channel::Three, 20),
        ],
    );
    let mut song = boot(&score, Some(&[0; 16]), &raw_options(), ())?;
    let (frames, channels) = render_channels(&mut song, 2000);
    assert!(has_sound(&frames));
    for (frame, channel) in frames.iter().zip(&channels) {
        let [zero, one, two, three] = channel.levels;
        assert!(
            (frame.left - sample_of(zero + three)).abs() <= 1,
            "{frame:?} {channel:?}"
        );
        assert!(
            (frame.right - sample_of(one + two)).abs() <= 1,
            "{frame:?} {channel:?}"
        );
    }
    Ok(())
}

// Invariant: a channel's level is its own; silent channels stay at zero.
#[test]
fn only_the_playing_channel_has_a_level() -> Result<(), BootError> {
    for (index, channel) in Channel::ALL.into_iter().enumerate() {
        let score = channels_score(started(stand_in_score()), &[(channel, LOUD)]);
        let mut song = boot_plain(&score)?;
        let (_, channels) = render_channels(&mut song, 2000);
        for other in (0..4).filter(|&other| other != index) {
            assert!(
                channels.iter().all(|frame| frame.levels[other] == 0.0),
                "{channel:?}"
            );
        }
        assert!(
            channels.iter().any(|frame| frame.levels[index] != 0.0),
            "{channel:?}"
        );
    }
    Ok(())
}

// Invariant: a channel modulating another is not heard, as Paula mutes it,
// so it shows no level either.
#[test]
fn modulator_channels_are_silent() -> Result<(), BootError> {
    use common::register::{AUDIO_CONTROL, MODULATE_PERIOD_0_TO_1, MODULATE_VOLUME_0_TO_1, SET};
    let modulations = Channel::ALL
        .into_iter()
        .enumerate()
        .map(|(index, channel)| (channel, index, MODULATE_PERIOD_0_TO_1 << index))
        .chain([(Channel::Zero, 0, MODULATE_VOLUME_0_TO_1)]);
    for (channel, index, modulation) in modulations {
        let setup =
            started(stand_in_score()).move_word_to_absolute(SET | modulation, AUDIO_CONTROL);
        let score = channels_score(setup, &[(channel, LOUD)]);
        let mut song = boot_plain(&score)?;
        let (_, channels) = render_channels(&mut song, 2000);
        assert!(
            channels.iter().all(|frame| frame.levels[index] == 0.0),
            "{channel:?} {modulation:#x}"
        );
        let state = song.channels()[index];
        assert!(state.modulates && state.dma, "{channel:?} {modulation:#x}");
        assert_eq!(state.frequency(), None);
    }
    Ok(())
}

// Invariant: levels stop where the song does, like the mix, whatever
// `channels`' length.
#[test]
fn channel_levels_stop_with_the_song() -> Result<(), BootError> {
    let program = start_tone(started(stand_in_score())).wait_for_line(200);
    let score = send(program, message::SONG_END).branch_to_self();
    let mut song = boot_plain(&score)?;

    let length = 2 * 312 * 227 / 80;
    let mut frames = vec![StereoFrame::default(); length];
    let mut stale = ChannelFrame::default();
    stale.levels = [1.0; 4];
    let mut channels = vec![stale; length + 10];
    let played = song.render_with_channels(&mut frames, &mut channels).played;
    assert!(played > 0 && played < length);
    assert!(
        channels[..played]
            .iter()
            .any(|frame| frame.levels[0] != 0.0)
    );
    assert!(
        channels[played..]
            .iter()
            .all(|frame| *frame == ChannelFrame::default())
    );
    assert_eq!(song.channels(), [ChannelState::default(); 4]);
    Ok(())
}

// Invariant: the snapshot shows the registers the guest wrote, volume as
// Paula plays it (capped at full).
#[test]
fn channel_state_follows_the_registers() -> Result<(), BootError> {
    let score = channels_score(started(stand_in_score()), &[(Channel::Two, 70)]);
    let mut song = boot_plain(&score)?;
    render(&mut song, 100);
    let [zero, one, two, three] = song.channels();
    assert_eq!(
        (two.period, two.volume, two.dma, two.modulates),
        (200, 64, true, false)
    );
    assert!(!zero.dma && !one.dma && !three.dma);
    let hz = two.frequency().unwrap_or_default();
    assert!((hz - 3_546_895.0 / 200.0).abs() < 0.01, "{hz}");
    assert_eq!(ChannelState::default().frequency(), None);

    // A channel's own DMA bit is not enough without the master switch.
    use common::register::{DMA_CONTROL, DMA_MASTER_ENABLE};
    let setup = started(stand_in_score()).store_bytes(&SQUARE_WAVE, SAMPLE_ADDRESS);
    let score = start_looping_sample(setup, Channel::Two, LOUD)
        .move_word_to_absolute(DMA_MASTER_ENABLE, DMA_CONTROL)
        .branch_to_self();
    let mut song = boot_plain(&score)?;
    render(&mut song, 100);
    let two = song.channels()[2];
    assert!(!two.dma);
    assert_eq!(two.frequency(), None);
    Ok(())
}

// Paula reloads a period of 0 as 65,536 and plays it, slowly.
#[test]
fn period_zero_is_the_slowest_pitch() -> Result<(), BootError> {
    use common::register::audio_period;
    let setup = started(stand_in_score()).store_bytes(&SQUARE_WAVE, SAMPLE_ADDRESS);
    let score = start_looping_sample(setup, Channel::One, LOUD)
        .move_word_to_absolute(0, audio_period(Channel::One))
        .branch_to_self();
    let mut song = boot_plain(&score)?;
    render(&mut song, 100);
    let hz = song.channels()[1].frequency().unwrap_or_default();
    assert!((hz - 3_546_895.0 / 65_536.0).abs() < 0.001, "{hz}");
    Ok(())
}

// C5: a looping channel at volume 0 is not heard, so it has no pitch.
#[test]
fn silent_channel_has_no_frequency() -> Result<(), BootError> {
    let score = channels_score(started(stand_in_score()), &[(Channel::One, 0)]);
    let mut song = boot_plain(&score)?;
    let (_, channels) = render_channels(&mut song, 100);
    assert!(channels.iter().all(|frame| frame.levels == [0.0; 4]));
    assert_eq!(
        song.channels()[1].frequency(),
        None,
        "{:?}",
        song.channels()[1]
    );
    Ok(())
}

// Invariant: the period is the one Paula plays, so an attached channel shows
// the pitch its modulator sets rather than the one the guest wrote.
#[test]
fn attached_channel_reports_the_period_it_plays() -> Result<(), BootError> {
    use common::register::{AUDIO_CONTROL, MODULATE_PERIOD_0_TO_1, SET};
    let setup = started(stand_in_score())
        .move_word_to_absolute(SET | MODULATE_PERIOD_0_TO_1, AUDIO_CONTROL);
    let score = channels_score(setup, &[(Channel::One, LOUD), (Channel::Zero, LOUD)]);
    let mut song = boot_plain(&score)?;
    render(&mut song, 100);
    // Channel 0's data words, the square wave's low half, set the period.
    assert_eq!(
        song.channels()[1].period,
        0xC0C0,
        "{:?}",
        song.channels()[1]
    );
    Ok(())
}
