// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use uade::players::ABYSS_HIGHEST_EXPERIENCE as AHX;

use super::*;

#[path = "../../../tests/common/lha_archive.rs"]
mod lha_archive;

use lha_archive::{Stored, archive};

const CRUISIN: &[u8] = include_bytes!("../../../songs/AHX.Cruisin");

fn bundle() -> Vec<u8> {
    archive(&[
        Stored::file("Cruisin\\readme.txt", b"Ripped by someone."),
        Stored::file("Cruisin\\AHX.Cruisin", CRUISIN),
        Stored::file("Cruisin\\AHX.Cruisin.info", &[0xE3, 0x10, 0, 1, 0, 0]),
        Stored::file("Cruisin\\AHX.samp", b"samples, named like a song"),
    ])
}

#[test]
fn a_single_module_is_one_song() {
    let archive = Archive::open(CRUISIN.to_vec(), "AHX.Cruisin").unwrap();
    assert_eq!(
        archive.songs(),
        [SongEntry {
            path: "AHX.Cruisin".to_owned(),
            player: AHX.name().to_owned(),
            by: DetectedBy::Content,
        }]
    );
}

// Invariant: only files a player takes are songs.
#[test]
fn an_archive_lists_only_what_plays() {
    let archive = Archive::open(bundle(), "Cruisin.lha").unwrap();
    assert_eq!(archive.files().count(), 4);
    let paths: Vec<String> = archive.songs().into_iter().map(|song| song.path).collect();
    assert_eq!(paths, ["Cruisin/AHX.Cruisin"]);
}

#[test]
fn a_broken_archive_does_not_open() {
    let mut bytes = bundle();
    let last = bytes.len() - 2;
    bytes[last] ^= 0xFF;
    assert!(Archive::open(bytes, "Cruisin.lha").is_err());
}

// Invariant: junk is an error, never a panic.
#[test]
fn junk_has_no_songs_and_does_not_play() {
    let archive = Archive::open(b"just some text".to_vec(), "notes.txt").unwrap();
    assert!(archive.songs().is_empty());
    assert!(matches!(
        archive.play("notes.txt", None),
        Err(PlayError::NotDetected(_))
    ));
    assert!(matches!(
        archive.play("elsewhere", None),
        Err(PlayError::NoSuchFile)
    ));
}

#[test]
fn a_song_in_an_archive_plays() {
    let archive = Archive::open(bundle(), "Cruisin.lha").unwrap();
    let mut playback = archive.play("Cruisin/AHX.Cruisin", None).unwrap();
    let mut out = vec![0.0; 2 * 44_336];
    assert!(playback.render(&mut out));
    assert!(out.iter().any(|&sample| sample != 0.0));
    assert!(out.iter().all(|sample| (-1.0..1.0).contains(sample)));
}

// Invariant: samples are the song's frames over 32768, however split.
#[test]
fn samples_are_the_songs_frames_scaled_whatever_the_split() {
    let archive = Archive::open(CRUISIN.to_vec(), "AHX.Cruisin").unwrap();
    let players = Players::new(&[&AHX]);
    let options = players.catalog().player(AHX.name()).unwrap().song_options();
    let files = SongFiles {
        score: SCORE,
        player: AHX.bytes(),
        module: Some(CRUISIN),
        name: "AHX.Cruisin",
    };
    let mut song = Song::boot(files, &options, players).unwrap();
    let mut frames = vec![StereoFrame::default(); 5_000];
    song.render(&mut frames);
    let expected: Vec<f32> = frames
        .iter()
        .flat_map(|frame| [frame.left, frame.right])
        .map(|level| f32::from(level) / 32768.0)
        .collect();

    let mut playback = archive.play("AHX.Cruisin", None).unwrap();
    let mut got = Vec::new();
    for size in [2, 14, 998, 3_000, 5_986].into_iter().cycle() {
        if got.len() >= expected.len() {
            break;
        }
        let mut out = vec![0.0; size.min(expected.len() - got.len())];
        playback.render(&mut out);
        got.extend(out);
    }
    assert_eq!(got, expected);
}

#[test]
fn an_odd_buffer_ends_in_silence() {
    let archive = Archive::open(CRUISIN.to_vec(), "AHX.Cruisin").unwrap();
    let mut playback = archive.play("AHX.Cruisin", None).unwrap();
    let mut out = vec![1.0; 2 * 4_000 + 1];
    playback.render(&mut out);
    assert_eq!(out.last(), Some(&0.0));
}

#[test]
fn subsongs_and_names_come_from_the_song() {
    let archive = Archive::open(CRUISIN.to_vec(), "AHX.Cruisin").unwrap();
    let playback = archive.play("AHX.Cruisin", Some(0)).unwrap();
    assert_eq!(playback.subsongs().map(|range| range.current), Some(0));
    assert!(playback.info().player_name.is_some());
}

fn companions_of(names: &[&str], module: &str) -> ArchiveCompanions {
    let stored: Vec<Stored<'_>> = names
        .iter()
        .map(|name| Stored::file(name, name.as_bytes()))
        .collect();
    Archive::open(archive(&stored), "x.lha")
        .unwrap()
        .companions(module)
}

// Invariant: a module's files are found as players spell them, in any case.
#[test]
fn module_companions_ignore_case() {
    let mut companions = companions_of(&["Tune\\mdat.song", "Tune\\SMP.song"], "Tune/mdat.song");
    assert_eq!(
        companions.load(CompanionPath::Module("tune/smp.song")),
        Some(b"Tune\\SMP.song".to_vec())
    );
    assert!(!companions.exists(CompanionPath::Module("Tune/smp.other")));
}

// Invariant: `Instruments:` is beside the module, not the archive's root.
#[test]
fn instruments_are_beside_the_module() {
    let mut companions = companions_of(
        &[
            "Song\\mod.song",
            "Song\\Instruments\\piano.ss",
            "Instruments\\piano.ss",
        ],
        "Song/mod.song",
    );
    assert_eq!(
        companions.load(CompanionPath::Instrument("piano.ss")),
        Some(b"Song\\Instruments\\piano.ss".to_vec())
    );
}

// Invariant: `ENV:` and `S:` come from the built-in players, never the archive.
#[test]
fn player_data_comes_from_the_players() {
    let mut companions = companions_of(&["EaglePlayer\\ahx.waves"], "song");
    let built_in = Players::all().load(CompanionPath::Environment("EaglePlayer/ahx.waves"));
    assert!(built_in.is_some());
    assert_eq!(
        companions.load(CompanionPath::Environment("EaglePlayer/ahx.waves")),
        built_in
    );
    assert!(!companions.exists(CompanionPath::Environment("nothing/here")));
}

#[test]
fn names_lose_volumes_and_backslashes() {
    assert_eq!(normalized("DH0:Music\\Song/mod.x"), "Music/Song/mod.x");
    assert_eq!(normalized("/abs/mod.x"), "abs/mod.x");
}

#[test]
fn icons_and_samples_are_told_by_their_suffix() {
    assert!(never_a_song("AHX.Cruisin.info"));
    assert!(never_a_song("dir/mod.X.INFO"));
    assert!(never_a_song("Older/hipc.samp"));
    assert!(!never_a_song(".info"));
    assert!(!never_a_song("info.mod"));
    assert!(!never_a_song("hipc.sampler"));
}

#[test]
fn lha_is_told_by_its_method() {
    assert!(is_lha(&bundle()));
    assert!(!is_lha(CRUISIN));
    assert!(!is_lha(b"ab"));
}
