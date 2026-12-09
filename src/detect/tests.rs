// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! eagleplayer.conf settings as parsed, including those not yet emulated.

use super::{PlayerCatalog, PlayerSetting};

#[test]
fn conf_lists_players_with_their_settings() {
    let catalog = PlayerCatalog::parse(
        "PTK-Prowiz\t\tprefixes=mod_doc\tepopt=type:st24\talways_ends\n\
         JasonPage\t\tprefixes=jpn,jpnd,jp\tbroken_song_end comment: never_ends\n",
    );
    assert_eq!(
        catalog
            .player("ptk-prowiz")
            .map(|player| player.settings.clone()),
        Some(vec![
            PlayerSetting::PlayerOption("type:st24".to_owned()),
            PlayerSetting::AlwaysEnds,
        ])
    );
    // `comment:` ends the line: never_ends is not a setting.
    assert_eq!(
        catalog
            .player("JasonPage")
            .map(|player| player.settings.clone()),
        Some(vec![PlayerSetting::BrokenSongEnd])
    );
}

#[test]
fn every_setting_and_prefix_is_kept() {
    let catalog = PlayerCatalog::parse("Some\tprefixes=a,b\tnever_ends\tspeed_hack\tNTSC\tfoo\n");
    let player = catalog.player("some");
    assert_eq!(
        player.map(|player| player.settings.clone()),
        Some(vec![
            PlayerSetting::NeverEnds,
            PlayerSetting::SpeedHack,
            PlayerSetting::Ntsc,
            PlayerSetting::Other("foo".to_owned()),
        ])
    );
    assert_eq!(
        player.map(|player| player.prefixes().to_vec()),
        Some(vec!["a".to_owned(), "b".to_owned()])
    );
}

// As UADE: setting names in any case; any word starting `comment` ends
// the line.
#[test]
fn conf_words_match_as_uade_matches_them() {
    let catalog = PlayerCatalog::parse("P\tprefixes=p\tEPOPT=type:x\tcomment=why never_ends\n");
    assert_eq!(
        catalog.player("P").map(|player| player.settings.clone()),
        Some(vec![PlayerSetting::PlayerOption("type:x".to_owned())])
    );
}
