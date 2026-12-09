// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! The generated players against the files they were made from.
#![cfg(feature = "players")]

use std::collections::BTreeSet;
use std::path::Path;

use uade::players::{ABYSS_HIGHEST_EXPERIENCE, PTK_PROWIZ, Players, TFMX_PRO};
use uade::{
    CompanionFiles, CompanionPath, PlayerCatalog, SCORE, Song, SongFiles, SongOptions, Status,
};

fn crate_file(path: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
}

fn names(catalog: &PlayerCatalog) -> Vec<(String, Vec<String>)> {
    catalog
        .players()
        .iter()
        .map(|player| (player.name().to_owned(), player.prefixes().to_vec()))
        .collect()
}

// Invariant: every player file has exactly one static, listed once.
#[test]
fn every_player_file_is_listed_once() -> std::io::Result<()> {
    let files: BTreeSet<String> =
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("players"))?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
    let listed: Vec<&str> = Players::all().iter().map(|player| player.name()).collect();
    let unique: BTreeSet<String> = listed.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(unique.len(), listed.len(), "duplicates");
    assert_eq!(unique, files);
    Ok(())
}

// Invariant: all players together give eagleplayer.conf's catalog, in
// order, less the entries UADE ships no player for (custom stays).
#[test]
fn all_players_give_the_whole_conf() -> Result<(), Box<dyn std::error::Error>> {
    let conf = String::from_utf8(crate_file("eagleplayer.conf")?)?;
    let mut expected = names(&PlayerCatalog::parse(&conf));
    expected.retain(|(name, _)| name != "TFMX-1.5-TFHD");
    assert_eq!(names(&Players::all().catalog()), expected);
    Ok(())
}

// Invariant: a catalog names only players it can boot (and custom).
#[test]
fn players_without_files_are_left_out() {
    let catalog = Players::all().catalog();
    assert!(catalog.player("TFMX-1.5-TFHD").is_none());
    assert!(catalog.player("custom").is_some());
}

// Invariant: one player's catalog has its own lines and custom's.
#[test]
fn one_players_catalog_keeps_custom_modules() {
    let only = names(&Players::new(&[&ABYSS_HIGHEST_EXPERIENCE]).catalog());
    let listed: Vec<&str> = only.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(listed, ["AbyssHighestExperience", "custom"]);
    let ahx = only
        .iter()
        .find(|(name, _)| name == "AbyssHighestExperience");
    assert_eq!(
        ahx.map(|(_, prefixes)| prefixes.as_slice()),
        Some(&["ahx".to_owned(), "thx".to_owned()][..])
    );
}

// PTK-Prowiz has a conf line per module format; all of them stay.
#[test]
fn players_keep_every_conf_line() {
    let only = names(&Players::new(&[&PTK_PROWIZ]).catalog());
    let prowiz = only.iter().filter(|(name, _)| name == "PTK-Prowiz").count();
    assert_eq!(prowiz, 8);
}

// Invariant: only the given players' companions, plus shared data, are served.
#[test]
fn companions_are_the_players_own() {
    let mut ahx = Players::new(&[&ABYSS_HIGHEST_EXPERIENCE]);
    let waves = ahx.load(CompanionPath::Environment("eagleplayer/AHX.WAVES"));
    assert!(waves.is_some_and(|bytes| !bytes.is_empty()));
    assert!(ahx.exists(CompanionPath::Environment("EaglePlayer/ahx")));
    assert!(!ahx.exists(CompanionPath::Environment("EaglePlayer/EP-TFMX_Pro.cfg")));
    assert!(ahx.exists(CompanionPath::Startup("dummy_file")));
    assert!(!ahx.exists(CompanionPath::Instrument("ahx")));
    assert!(!ahx.exists(CompanionPath::Module("EaglePlayer/ahx")));
    let mut tfmx = Players::new(&[&TFMX_PRO]);
    assert!(tfmx.exists(CompanionPath::Environment("EaglePlayer/EP-TFMX_Pro.cfg")));
    assert!(!tfmx.exists(CompanionPath::Environment("EaglePlayer/ahx")));
}

// Invariant: a set hands out only its own players.
#[test]
fn players_are_found_by_name_in_their_set() {
    let ahx = Players::new(&[&ABYSS_HIGHEST_EXPERIENCE]);
    let found = ahx
        .get("abysshighestexperience")
        .map(|player| player.name());
    assert_eq!(found, Some("AbyssHighestExperience"));
    assert!(ahx.get("TFMX-Pro").is_none());
    assert!(Players::all().get("TFMX-Pro").is_some());
}

// Invariant: a song plays from the crate alone.
#[test]
fn a_song_plays_with_one_player() -> Result<(), Box<dyn std::error::Error>> {
    let module = crate_file("songs/AHX.Cruisin")?;
    let catalog = Players::new(&[&ABYSS_HIGHEST_EXPERIENCE]).catalog();
    let detection = catalog.detect(&module, "AHX.Cruisin")?;
    assert_eq!(detection.player.name(), ABYSS_HIGHEST_EXPERIENCE.name());
    let song = Song::boot(
        SongFiles {
            score: SCORE,
            player: ABYSS_HIGHEST_EXPERIENCE.bytes(),
            module: Some(&module),
            name: "AHX.Cruisin",
        },
        &SongOptions::default(),
        Players::new(&[&ABYSS_HIGHEST_EXPERIENCE]),
    )?;
    assert_eq!(song.status(), Status::Playing);
    Ok(())
}
