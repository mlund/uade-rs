// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Format detection: which eagleplayer plays a file, by content first and
//! then by name, as UADE's frontends decide (eagleplayer.c, amifilemagic.c).

#[expect(
    dead_code,
    reason = "shared test helpers; each test binary uses a subset"
)]
mod common;

use common::uade_file;
use proptest::prelude::*;
use std::collections::BTreeMap;
use uade_core::{
    CompanionFiles, CompanionPath, DetectedBy, Filter, NotDetected, Panning, PlayerCatalog,
    PlayerSetting,
};

/// Lines from UADE's eagleplayer.conf, plus a content-only player.
const CONF: &str = "\
# comment line
AbyssHighestExperience\tprefixes=ahx,thx
PTK-Prowiz\t\tprefixes=mod_doc\tepopt=type:st24\talways_ends
CustomMade\t\tprefixes=cm,rk,rkb\tignore_player_check
JasonPage\t\tprefixes=jpn,jpnd,jp\tbroken_song_end comment: never_ends
OnlyByContent\t\tprefixes=obc\tdetect_format_by_content
DIGIBooster\t\tprefixes=digi
DaveLowe\t\tprefixes=dl
Pumatracker\t\tprefixes=puma
";

fn catalog() -> PlayerCatalog {
    PlayerCatalog::parse(CONF)
}

/// The chosen player's name and how it was chosen.
fn detect(module: &[u8], file_name: &str) -> Result<(String, DetectedBy), NotDetected> {
    let catalog = catalog();
    let detection = catalog.detect(module, file_name)?;
    Ok((detection.player.name().to_owned(), detection.by))
}

fn by_content(name: &str) -> Result<(String, DetectedBy), NotDetected> {
    Ok((name.to_owned(), DetectedBy::Content))
}

fn by_name(name: &str) -> Result<(String, DetectedBy), NotDetected> {
    Ok((name.to_owned(), DetectedBy::FileName))
}

/// `bytes` at `offset` in an otherwise zero file of `length` bytes.
fn file_with(offset: usize, bytes: &[u8], length: usize) -> Vec<u8> {
    let mut file = vec![0; length];
    if let Some(slot) = file.get_mut(offset..offset + bytes.len()) {
        slot.copy_from_slice(bytes);
    }
    file
}

#[test]
fn conf_lists_players_with_their_settings() {
    let catalog = catalog();
    assert_eq!(catalog.players().len(), 8);
    let ptk = catalog.player("ptk-prowiz");
    assert_eq!(
        ptk.map(|player| player.settings().to_vec()),
        Some(vec![
            PlayerSetting::PlayerOption("type:st24".to_owned()),
            PlayerSetting::AlwaysEnds,
        ])
    );
    // `comment:` ends the line: never_ends is not a setting.
    let jason = catalog.player("JasonPage");
    assert_eq!(
        jason.map(|player| player.settings().to_vec()),
        Some(vec![PlayerSetting::BrokenSongEnd])
    );
}

#[test]
fn every_setting_and_prefix_is_kept() {
    let catalog = PlayerCatalog::parse("Some\tprefixes=a,b\tnever_ends\tspeed_hack\tNTSC\tfoo\n");
    let player = catalog.player("some");
    assert_eq!(
        player.map(|player| player.settings().to_vec()),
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

// Players can carry their own filter and panning.
#[test]
fn players_can_set_filter_and_panning() {
    let catalog = PlayerCatalog::parse(
        "Bright\tprefixes=b\tno_filter\ta500\tpanning=1,0\n\
         Plain\tprefixes=p\n\
         Wide\tprefixes=w\ta1200\tno_panning\n\
         Broken\tprefixes=x\tpanning=3\n",
    );
    let settings = |name| {
        catalog
            .player(name)
            .map(|player| player.settings().to_vec())
    };
    assert_eq!(
        settings("Bright"),
        Some(vec![
            PlayerSetting::Filter(Filter::Off),
            PlayerSetting::Filter(Filter::A500),
            PlayerSetting::Panning(Panning::new(1.0).unwrap_or(Panning::HARD_STEREO)),
        ])
    );
    let options = |name| catalog.player(name).map(|player| player.song_options());
    let bright = options("Bright");
    assert_eq!(bright.as_ref().map(|o| o.filter), Some(Filter::Off));
    assert_eq!(bright.map(|o| o.panning), Panning::new(1.0));
    let plain = options("Plain");
    assert_eq!(plain.as_ref().map(|o| o.filter), Some(Filter::A500));
    assert_eq!(plain.map(|o| o.panning), Some(Panning::UADE_DEFAULT));
    let wide = options("Wide");
    assert_eq!(wide.as_ref().map(|o| o.filter), Some(Filter::A1200));
    assert_eq!(wide.map(|o| o.panning), Some(Panning::HARD_STEREO));
    // An out-of-range value means no panning, as in UADE.
    assert_eq!(
        options("Broken").map(|o| o.panning),
        Some(Panning::HARD_STEREO)
    );
}

// As UADE: a name part of 16 or more characters is never a prefix.
#[test]
fn long_name_parts_are_not_prefixes() {
    let catalog = PlayerCatalog::parse("Long\tprefixes=abcdefghijklmno,abcdefghijklmnop\n");
    let found = |name: &str| catalog.detect(&[0xEE; 64], name).is_ok();
    assert!(found("abcdefghijklmno.tune"));
    assert!(!found("abcdefghijklmnop.tune"));
}

#[test]
fn refusals_explain_themselves() {
    assert!(NotDetected::Packed.to_string().contains("packed"));
    assert!(NotDetected::NotMusic.to_string().contains("not music"));
    assert!(NotDetected::Unknown.to_string().contains("no player"));
}

// As UADE: setting names in any case; any word starting `comment` ends
// the line.
#[test]
fn conf_words_match_as_uade_matches_them() {
    let catalog = PlayerCatalog::parse("P\tprefixes=p\tEPOPT=type:x\tcomment=why never_ends\n");
    assert_eq!(
        catalog.player("P").map(|player| player.settings().to_vec()),
        Some(vec![PlayerSetting::PlayerOption("type:x".to_owned())])
    );
}

#[test]
fn windows_paths_are_named_by_their_last_part() {
    assert_eq!(
        detect(&[0xEE; 64], "C:\\mods\\AHX.tune"),
        by_name("AbyssHighestExperience")
    );
}

#[test]
fn player_settings_become_song_options() {
    let catalog = catalog();
    let options = |name: &str| catalog.player(name).map(|player| player.song_options());
    let ptk = options("PTK-Prowiz");
    assert_eq!(
        ptk.map(|options| options.player_options),
        Some(vec!["type:st24".to_owned()])
    );
    assert_eq!(
        options("CustomMade").map(|options| options.ignore_player_check),
        Some(true)
    );
    assert_eq!(
        options("JasonPage").map(|options| options.ignore_player_song_end),
        Some(true)
    );
}

#[test]
fn ahx_header_is_detected_by_content() {
    assert_eq!(
        detect(b"THX\x01 rest of song", "tune"),
        by_content("AbyssHighestExperience")
    );
}

// Invariant: content beats the file name.
#[test]
fn content_beats_the_file_name() {
    assert_eq!(
        detect(b"THX\x00 song", "dl.pretending"),
        by_content("AbyssHighestExperience")
    );
}

#[test]
fn prefix_then_suffix_decide_without_content() {
    let nothing = [0xEE; 64];
    assert_eq!(
        detect(&nothing, "AHX.Cruisin"),
        by_name("AbyssHighestExperience")
    );
    assert_eq!(
        detect(&nothing, "songs/cruisin.Ahx"),
        by_name("AbyssHighestExperience")
    );
    assert_eq!(detect(&nothing, "jp.one.cm"), by_name("JasonPage"));
    assert_eq!(detect(&nothing, "no-dots"), Err(NotDetected::Unknown));
    assert_eq!(detect(&nothing, "x.unknown"), Err(NotDetected::Unknown));
}

#[test]
fn content_only_players_are_not_chosen_by_name() {
    assert_eq!(detect(&[0xEE; 64], "obc.tune"), Err(NotDetected::Unknown));
}

// A family match with no format (THX with an unknown version) ends the
// content search; the name decides instead.
#[test]
fn unrecognised_variant_falls_back_to_the_name() {
    assert_eq!(detect(b"THX\x02 song", "dl.tune"), by_name("DaveLowe"));
}

#[test]
fn content_without_a_listed_player_falls_back_to_the_name() {
    // An Oktalyzer header; the test catalog has no Oktalyzer player.
    assert_eq!(detect(b"OKTASONG....", "dl.tune"), by_name("DaveLowe"));
}

#[test]
fn ids_at_fixed_offsets_are_detected() {
    assert_eq!(
        detect(&file_with(0, b"DIGI Booster module", 64), ""),
        by_content("DIGIBooster")
    );
    assert_eq!(
        detect(&file_with(0x24, b"UNCLEART", 64), ""),
        by_content("DaveLowe")
    );
    // UADE deliberately leaves some ids undetected.
    assert_eq!(
        detect(&file_with(0, b"YM!", 64), "x"),
        Err(NotDetected::Unknown)
    );
}

#[test]
fn pumatracker_is_found_after_its_pattern_table() {
    // 2 patterns: the table ends (2 + 1) * 14 bytes in.
    let table = 3 * 14;
    let mut file = file_with(80 + table, b"patt", 200);
    if let Some(slot) = file.get_mut(87 + table..92 + table) {
        slot.copy_from_slice(b" patt");
    }
    file[13] = 2;
    assert_eq!(detect(&file, ""), by_content("Pumatracker"));
}

#[test]
fn packed_and_non_music_files_are_refused() {
    let mut packed = b"XPKF\0\0\0\x08SQSH".to_vec();
    packed.resize(16, 0);
    assert_eq!(detect(&packed, "ahx.tune"), Err(NotDetected::Packed));
    let mut wav = file_with(0, b"RIFF\0\0\0\0WAVEfmt ", 64);
    wav[36..40].copy_from_slice(b"data");
    assert_eq!(detect(&wav, "ahx.tune"), Err(NotDetected::NotMusic));
}

#[test]
fn empty_files_are_unknown() {
    assert_eq!(detect(&[], "ahx.tune"), Err(NotDetected::Unknown));
}

proptest! {
    // Invariant: detection never panics, whatever the bytes and name.
    #[test]
    fn detect_never_panics(
        module in prop::collection::vec(any::<u8>(), 0..2048),
        name in ".*",
    ) {
        let _ = catalog().detect(&module, &name);
    }

    // Short files read as if every byte past the end mismatches: the
    // marker tests near the end of a buffer must not wrap or panic.
    #[test]
    fn detect_never_panics_near_markers(
        marker in prop::sample::select(vec![
            &b"THX"[..], b"MMD0", b"RJP", b"FORM", b"MUGICIAN", b"XPKF",
            &[0x4E, 0xFA], &[0x48, 0xE7, 0xF1, 0xFE, 0x61, 0x00],
        ]),
        tail in prop::collection::vec(any::<u8>(), 0..40),
    ) {
        let mut module = marker.to_vec();
        module.extend(tail);
        let _ = catalog().detect(&module, "x.y");
    }
}

#[test]
fn real_conf_detects_the_reference_song() -> Result<(), Box<dyn std::error::Error>> {
    let conf = String::from_utf8(uade_file("eagleplayer.conf")?)?;
    let catalog = PlayerCatalog::parse(&conf);
    assert!(catalog.players().len() > 150);
    let song = uade_file("songs/AHX.Cruisin")?;
    let detection = catalog.detect(&song, "renamed.bin")?;
    assert_eq!(detection.player.name(), "AbyssHighestExperience");
    assert_eq!(detection.by, DetectedBy::Content);
    let detection = catalog.detect(&[0; 16], "AHX.Cruisin")?;
    assert_eq!(detection.by, DetectedBy::FileName);
    Ok(())
}

// amifilemagic.c only looks for Whittaker's LEA when the branch target is
// below `bufsize - 17`; nearer the end the branch is taken with no tag and
// the name decides.
#[test]
fn whittaker_target_near_the_end_falls_back_to_the_name() {
    let conf = "DavidWhittaker\tprefixes=dw\nAbyssHighestExperience\tprefixes=ahx\n";
    let catalog = PlayerCatalog::parse(conf);
    let length = 64;
    let target: u16 = 64 - 17;
    let mut module = file_with(0, &[0x48, 0xE7, 0xF1, 0xFE, 0x61, 0x00], length);
    if let Some(slot) = module.get_mut(6..8) {
        slot.copy_from_slice(&target.to_be_bytes());
    }
    let lea = 6 + usize::from(target) + 8;
    if let Some(slot) = module.get_mut(lea..lea + 2) {
        slot.copy_from_slice(&[0x47, 0xFA]);
    }
    let detection = catalog.detect(&module, "tune.ahx");
    assert_eq!(
        detection.map(|found| (found.player.name().to_owned(), found.by)),
        Ok(("AbyssHighestExperience".to_owned(), DetectedBy::FileName))
    );
}

// eagleplayer.c prepends each attribute, and uadeconf.c walks that list into
// the options score receives, so C hands a player its `epopt=`s last first.
#[test]
fn player_options_reach_score_in_uade_order() {
    let catalog = PlayerCatalog::parse("PTK-Prowiz\tprefixes=x\tepopt=type:st24\tepopt=vblank\n");
    let options = catalog
        .player("PTK-Prowiz")
        .map(|player| player.song_options().player_options);
    assert_eq!(
        options,
        Some(vec!["vblank".to_owned(), "type:st24".to_owned()])
    );
}

// In C a500/a1200/no_filter/no_panning are flag bits, applied
// in eagleplayer.c's table order before any panning= attribute
// (uadeconf.c set_options...: flags first), and no_filter is its own
// switch (uadecontrol.c), so word order does not decide.
#[test]
fn filter_and_panning_words_combine_as_uade_flags() {
    let catalog = PlayerCatalog::parse(
        "NoFilterLast\tprefixes=n\ta1200\tno_filter\n\
         BothModels\tprefixes=m\ta500\ta1200\n\
         PanAfterNoPan\tprefixes=q\tno_panning\tpanning=0.5\n",
    );
    let options = |name| catalog.player(name).map(|player| player.song_options());
    assert_eq!(options("NoFilterLast").map(|o| o.filter), Some(Filter::Off));
    assert_eq!(options("BothModels").map(|o| o.filter), Some(Filter::A1200));
    assert_eq!(
        options("PanAfterNoPan").map(|o| o.panning),
        Panning::new(0.5)
    );
}

/// Each content tag as a player of the same name, so a test sees which
/// rule matched.
const TAGS: &[&str] = &[
    "MOD_PC",
    "SOG",
    "JPO",
    "SA_old",
    "SA",
    "MON",
    "FRED",
    "MA",
    "SA-P",
    "DW",
    "MMD3",
    "OCTAMED",
    "MED",
    "MUG",
    "MUG2",
    "SYN",
    "APS",
    "ICE",
    "SID1",
    "TRONIC",
    "CUST",
    "TFHD1.5",
    "TFHDPro",
    "TFHD7V",
    "MDAT",
    "TFMX1.5",
    "TFMX7V",
    "MDST",
    "MOD_NTK",
    "MOD_NTK1",
    "MOD_NTK2",
    "MOD_FLT4",
    "MOD_FLT8",
    "MOD",
    "MOD_NTKAMP",
    "MOD_COMP",
    "MOD_DOC",
    "MOD15",
    "MOD15_UST",
    "MOD15_MST",
    "MOD15_ST-IV",
    "SKT",
    "RJ",
];

/// The tag the content alone gives, if any.
fn content_tag(file: &[u8]) -> Option<String> {
    let conf: String = TAGS
        .iter()
        .map(|tag| format!("{tag}\tprefixes={tag}\n"))
        .collect();
    let catalog = PlayerCatalog::parse(&conf);
    catalog
        .detect(file, "neutral")
        .ok()
        .filter(|detection| detection.by == DetectedBy::Content)
        .map(|detection| detection.player.name().to_owned())
}

/// A file just long enough for `marker` at $438.
fn marked(marker: &[u8]) -> Vec<u8> {
    file_of(0x43C, &[(0x438, marker)])
}

/// [`file_of`] with `base` pieces written before `pieces`.
fn file_over(length: usize, base: &[(usize, &[u8])], pieces: &[(usize, &[u8])]) -> Vec<u8> {
    let all: Vec<(usize, &[u8])> = base.iter().chain(pieces).copied().collect();
    file_of(length, &all)
}

/// A zero file of `length` bytes with `pieces` written in.
fn file_of(length: usize, pieces: &[(usize, &[u8])]) -> Vec<u8> {
    let mut file = vec![0; length];
    for (offset, bytes) in pieces {
        if let Some(slot) = file.get_mut(*offset..offset + bytes.len()) {
            slot.copy_from_slice(bytes);
        }
    }
    file
}

/// Asserts each file gives `tag` (or no tag, for `None`).
fn assert_tags(cases: &[(Option<&str>, Vec<u8>)]) {
    for (index, (tag, file)) in cases.iter().enumerate() {
        assert_eq!(content_tag(file).as_deref(), *tag, "case {index}");
    }
}

// amifilemagic.c mod32check: a channel count at $438.
#[test]
fn multichannel_mods_are_found_by_their_marker() {
    let at_438 = |marker: &[u8]| file_of(0x440, &[(0x438, marker)]);
    assert_tags(&[
        (Some("MOD_PC"), at_438(b"12CH")),
        (Some("MOD_PC"), at_438(b"8CHN")),
        (Some("MOD_PC"), at_438(b"TDZ")),
        (Some("MOD_PC"), at_438(b"OCTA")),
        (Some("MOD_PC"), at_438(b"CD81")),
        (None, at_438(b"1xCH")),
        (None, at_438(b"x1CH")),
        (None, at_438(b"12CX")),
        (None, at_438(b"xCHN")),
        // The marker must end before the file does.
        (None, file_of(0x43B, &[(0x438, b"TDZ")])),
    ]);
}

#[test]
fn hippel_players_are_found_by_their_jumps() {
    assert_tags(&[
        (
            Some("SOG"),
            file_of(64, &[(0, &[0x60]), (2, &[0x60]), (4, &[0x48, 0xE7])]),
        ),
        (
            Some("SOG"),
            file_of(64, &[(0, &[0x60]), (2, &[0x60]), (4, &[0x41, 0xFA])]),
        ),
        (
            Some("SOG"),
            file_of(64, &[(0, &[0x60, 0]), (4, &[0x60, 0]), (8, &[0x48, 0xE7])]),
        ),
        (
            Some("SOG"),
            file_of(
                64,
                &[
                    (0, &[0x60, 0]),
                    (4, &[0x60, 0]),
                    (8, &[0x60, 0]),
                    (12, &[0x60, 0]),
                    (16, &[0x48, 0xE7]),
                ],
            ),
        ),
    ]);
}

#[test]
fn steve_turner_needs_every_instruction() {
    let pieces: [(usize, &[u8]); 7] = [
        (0x00, &[0x2B, 0x7C]),
        (0x08, &[0x2B, 0x7C]),
        (0x10, &[0x2B, 0x7C]),
        (0x18, &[0x2B, 0x7C]),
        (0x20, &[0x30, 0x3C, 0x00, 0xFF]),
        (0x24, &[0x32, 0x00, 0x4E, 0xB9]),
        (0x2C, &[0x4E, 0x75]),
    ];
    let mut cases = vec![(Some("JPO"), file_of(64, &pieces))];
    for missing in 0..pieces.len() {
        let partial: Vec<_> = pieces
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != missing)
            .map(|(_, piece)| *piece)
            .collect();
        cases.push((None, file_of(64, &partial)));
    }
    assert_tags(&cases);
}

#[test]
fn jump_table_players_are_told_apart() {
    let jumps = |extra: &[(usize, &[u8])]| {
        let mut pieces: Vec<(usize, &[u8])> =
            vec![(0, &[0x4E, 0xFA]), (4, &[0x4E, 0xFA]), (8, &[0x4E, 0xFA])];
        pieces.extend_from_slice(extra);
        file_of(256, &pieces)
    };
    let sonic = |third: u8, seventh: u8, eleventh: u8| {
        jumps(&[
            (2, &[0x00, third]),
            (6, &[0x06, seventh]),
            (10, &[0x07, eleventh]),
        ])
    };
    assert_tags(&[
        (Some("SA_old"), sonic(0x2A, 0xFC, 0x7C)),
        (Some("SA"), sonic(0x1A, 0xC6, 0x3A)),
        (None, sonic(0x1A, 0xC6, 0x00)),
        // Jumps without Sonic Arranger's offsets: Mark II's check runs.
        (
            Some("MON"),
            jumps(&[
                (2, &[0x00, 0x10]),
                (0x12, &[0x4B, 0xFA]),
                (0x16, &[0x08, 0xAD, 0, 0]),
            ]),
        ),
        (None, jumps(&[(2, &[0x00, 0x10]), (0x12, &[0x4B, 0xFA])])),
        (
            Some("FRED"),
            jumps(&[
                (0xC, &[0x4E, 0xFA]),
                (0x10, &[0x4E, 0x75, 0x47, 0xFA]),
                (0x1C, &[0x4E, 0x75]),
            ]),
        ),
    ]);
}

#[test]
fn signature_strings_need_all_their_parts() {
    let sonic_packed = |byte_7: u8, byte_21: u8| {
        file_of(
            64,
            &[
                (0, &[0, 0, 0, 0x28]),
                (7, &[byte_7]),
                (0x20, &[0x21, byte_21, 0xFF, 0xFF]),
            ],
        )
    };
    assert_tags(&[
        (
            Some("MA"),
            file_of(0x240, &[(0x16C, b"sa-team 89"), (0x234, b"dynamite89")]),
        ),
        (None, file_of(0x240, &[(0x16C, b"sa-team 89")])),
        (None, file_of(0x240, &[(0x234, b"dynamite89")])),
        (Some("SA-P"), sonic_packed(0x40, 0x54)),
        (Some("SA-P"), sonic_packed(0x34, 0x44)),
        (None, sonic_packed(0x33, 0x54)),
        (None, sonic_packed(0x40, 0x55)),
        (
            None,
            file_of(
                64,
                &[
                    (0, &[0, 0, 0, 0x28]),
                    (7, &[0x40]),
                    (0x21, &[0x54, 0xFF, 0xFF]),
                ],
            ),
        ),
        (
            None,
            file_of(64, &[(7, &[0x40]), (0x20, &[0x21, 0x54, 0xFF, 0xFF])]),
        ),
        (
            None,
            file_of(
                64,
                &[(0, &[0, 0, 0, 0x28]), (7, &[0x40]), (0x20, &[0x21, 0x54])],
            ),
        ),
    ]);
}

#[test]
fn whittaker_lea_is_searched_after_the_branch() {
    let whittaker = |lea_at: usize| {
        file_of(
            64,
            &[
                (0, &[0x48, 0xE7, 0xF1, 0xFE, 0x61, 0x00, 0x00, 0x10]),
                (lea_at, &[0x47, 0xFA]),
            ],
        )
    };
    assert_tags(&[
        (Some("DW"), whittaker(0x16)),
        (Some("DW"), whittaker(0x1A)),
        (None, whittaker(0x20)),
    ]);
}

#[test]
fn med_flavours_come_from_the_song_flags() {
    // Song info at $10; its flags 767 and 768 bytes in.
    let med = |version: u8, channels: u8, mixing: u8| {
        file_of(
            0x400,
            &[
                (0, &[b'M', b'M', b'D', version]),
                (8, &[0, 0, 0, 0x10]),
                (0x10 + 767, &[channels, mixing, 0]),
            ],
        )
    };
    assert_tags(&[
        (Some("MED"), med(b'0', 0, 0)),
        (Some("OCTAMED"), med(b'1', 0x40, 0)),
        (Some("MMD3"), med(b'3', 0, 0x80)),
        (Some("MMD3"), med(b'2', 0x40, 0x80)),
        (None, med(b'4', 0, 0)),
    ]);
}

#[test]
fn other_ids_are_checked_exactly() {
    let mugician = |version: u8| file_of(64, &[(1, b"MUGICIAN"), (9, &[version])]);
    let synthesis = |version: u8, dot: u8| file_of(64, &[(0, b"Synth"), (5, &[version, dot])]);
    let aprosys = |count: u8| file_of(64, &[(0, b"ADRVPACK"), (11, &[count])]);
    let xpk = |size: u8, method: &[u8]| file_of(16, &[(0, b"XPKF"), (7, &[size]), (8, method)]);
    assert_tags(&[
        (Some("MUG"), mugician(b'1')),
        (Some("MUG2"), mugician(b'2')),
        (Some("SYN"), synthesis(b'3', b'.')),
        (None, synthesis(b'4', b'.')),
        (None, synthesis(b'3', b',')),
        (Some("APS"), aprosys(1)),
        (None, aprosys(0)),
        (Some("ICE"), file_of(0x600, &[(0x5B8, b"IT10")])),
        (Some("ICE"), file_of(0x600, &[(0x5B8, b"MTN\0")])),
    ]);
    // Packed only when the size and method both match.
    let catalog = catalog();
    assert_eq!(
        catalog.detect(&xpk(8, b"SQSH"), "x").err(),
        Some(NotDetected::Packed)
    );
    assert_ne!(
        catalog.detect(&xpk(9, b"SQSH"), "x").err(),
        Some(NotDetected::Packed)
    );
    assert_ne!(
        catalog.detect(&xpk(8, b"NUKE"), "x").err(),
        Some(NotDetected::Packed)
    );
}

// amifilemagic.c sid1test: a `lea` to the SidMon credit, or Kyzer's code
// signatures.
#[test]
fn sidmon_is_found_by_its_credit_or_code() {
    const CREDIT: &[u8] = b" SID-MON BY R.v.VLIET  (c) 1988 ";
    const SCX: &[u8] = b" Ripped with SCX Ripper ";
    // `lea credit(pc)` at `at`; the credit lies at at + 2 + displacement.
    let lea = |at: usize, credit: &[u8], length: usize| {
        file_of(
            length,
            &[(at, &[0x41, 0xFA, 0x00, 0x10]), (at + 0x12, credit)],
        )
    };
    let with_text = |return_op: [u8; 2]| {
        file_of(
            0x260,
            &[
                (0, &[0x08, 0xF9, 0, 1, 0, 0xBB, 0x41, 0xFA]),
                (0x25C, &return_op),
            ],
        )
    };
    let without_text = |last: u8| {
        file_of(
            0x40,
            &[
                (0, &[0x41, 0xFA]),
                (4, &[0xD1, 0xE8, 0xFF, 0xD4, 0x43, 0xFA]),
                (12, &[0x22, last]),
            ],
        )
    };
    assert_tags(&[
        (Some("SID1"), lea(0, CREDIT, 0x200)),
        (Some("SID1"), lea(0, SCX, 0x200)),
        (Some("SID1"), lea(0x100, CREDIT, 0x200)),
        (None, lea(0x102, CREDIT, 0x200)),
        (None, lea(0, &CREDIT[1..], 0x200)),
        // The credit must start more than 32 bytes before the end, even in a short file.
        (Some("SID1"), lea(0, SCX, 0x33)),
        (None, lea(0, SCX, 0x32)),
        // Files under 32 bytes skip that check, as UADE's unsigned sum wraps.
        (
            Some("SID1"),
            file_over(28, &[(0, &[0x41, 0xFA, 0x00, 0x02]), (4, SCX)], &[]),
        ),
        (Some("SID1"), with_text([0x4E, 0x75])),
        (Some("SID1"), with_text([0x4E, 0x79])),
        (None, with_text([0x4E, 0x74])),
        (Some("SID1"), without_text(0x88)),
        (None, without_text(0x89)),
    ]);
}

// amifilemagic.c tronictest: four sizes lead to a table whose first entry
// points at the player's signature.
#[test]
fn tronic_is_found_through_its_tables() {
    // Sizes all zero: the table is at $10; its entry `entry` points on.
    let tronic = |sizes: &[u8], entry: u8, length: usize| {
        file_of(
            length,
            &[
                (2, sizes),
                (0x11, &[entry]),
                (0x24, &[0x00, 0x58, 0x00, 0xB0]),
            ],
        )
    };
    assert_tags(&[
        (Some("TRONIC"), tronic(&[], 0x10, 0x40)),
        // An odd table or entry is refused, as the player's `btst #0` does.
        (None, tronic(&[0, 1], 0x10, 0x40)),
        (None, tronic(&[], 0x11, 0x40)),
        // Both must lie inside the file.
        (Some("TRONIC"), tronic(&[], 0x10, 0x29)),
        (None, tronic(&[], 0x10, 0x28)),
        (
            None,
            file_of(0x40, &[(0x11, &[0x10]), (0x24, &[0x00, 0x58, 0x00, 0xB1])]),
        ),
    ]);
}

// amifilemagic.c: a hunk file whose code names Delirium and points at its
// tags.
#[test]
fn custom_players_are_hunk_files_with_delirium_tags() {
    const HUNK: &[u8] = &[0, 0, 3, 0xF3];
    // First hunk at $1C; `mark` at $1C + `at`; tags 8 bytes past the offset.
    let custom = |mark: &[u8], at: usize, tag: &[u8]| {
        let offset = [0, 0x20 + u8::try_from(at).unwrap_or(0)];
        file_of(
            0x100,
            &[
                (0, HUNK),
                (0x1C + at, mark),
                (0x1C + at + 10, &offset),
                (0x1C + 0x20 + at + 8, tag),
            ],
        )
    };
    let tag: &[u8] = &[0x80, 0x00, 0x44, 0x55];
    assert_tags(&[
        (Some("CUST"), custom(b"DELIRIUM", 0, tag)),
        (Some("CUST"), custom(b"DELIRIUM", 0x3F, tag)),
        (None, custom(b"DELIRIUM", 0x40, tag)),
        // As UADE: any one letter of "DELI" in its place is enough.
        (Some("CUST"), custom(b"xxxI", 0, tag)),
        (None, custom(b"DELIRIUM", 0, &[0x80, 0x00, 0x44, 0x56])),
        // Short files skip the end checks, as UADE's unsigned sums wrap.
        (
            Some("CUST"),
            file_of(0x28, &[(0, HUNK), (0x1C, b"D"), (0x20, tag)]),
        ),
        // Any hunk file ends the search, as in UADE.
        (None, file_of(0x100, &[(0, HUNK), (0x100 - 4, b"PWR.")])),
    ]);
}

/// A file starting with `header` that passes TFMX's size check.
fn tfmx_of(header: &[u8], pieces: &[(usize, &[u8])]) -> Vec<u8> {
    file_over(0x1800, &[(0, header)], pieces)
}

// amifilemagic.c tfmxtest: one-file TFHD versions.
#[test]
fn tfmx_single_files_name_their_version() {
    assert_tags(&[
        (Some("TFHD1.5"), tfmx_of(b"TFHD", &[(8, &[1])])),
        (Some("TFHDPro"), tfmx_of(b"TFHD", &[(8, &[2])])),
        (Some("TFHD7V"), tfmx_of(b"TFHD", &[(8, &[3])])),
        (None, tfmx_of(b"TFHD", &[(8, &[4])])),
        (Some("TFHD1.5"), file_of(0x209, &[(0, b"TFHD"), (8, &[1])])),
        (None, file_of(0x208, &[(0, b"TFHD"), (8, &[1])])),
    ]);
}

// amifilemagic.c tfmxtest: TFMX 1.x songs by their empty first text line,
// less the known TFMX Pro songs among them.
#[test]
fn tfmx_one_songs_are_told_from_pro() {
    let empty: (usize, &[u8]) = (16, b"(Empty)         ");
    assert_tags(&[
        (Some("TFMX1.5"), tfmx_of(b"TFMX-SONG ", &[empty])),
        (Some("TFMX1.5"), tfmx_of(b"TFMX_SONG ", &[empty])),
        (Some("TFMX1.5"), tfmx_of(b"tfmxsong\0\0\0\x02", &[empty])),
        (
            Some("TFMX1.5"),
            tfmx_of(b"TFMX-SONG ", &[(16, b"0=endgegner     ")]),
        ),
        (
            Some("TFMX1.5"),
            tfmx_of(b"TFMX-SONG ", &[(16, b"Date : 14.10.90 ")]),
        ),
        // Rock 'n Roll: a space at 4 is enough.
        (Some("TFMX1.5"), tfmx_of(b"TFMX \0\0\x01", &[])),
        // Data where 1.x has none: Pro.
        (Some("MDAT"), tfmx_of(b"TFMX-SONG ", &[empty, (467, &[1])])),
        // Known Pro songs.
        (
            Some("MDAT"),
            tfmx_of(b"TFMX-SONG ", &[empty, (14, &[0x0E, 0x60])]),
        ),
        (
            Some("MDAT"),
            tfmx_of(
                b"TFMX-SONG ",
                &[empty, (14, &[0x08, 0x60]), (4644, &[0x09, 0x0C])],
            ),
        ),
        (
            Some("TFMX1.5"),
            tfmx_of(b"TFMX-SONG ", &[empty, (14, &[0x08, 0x60])]),
        ),
        (
            Some("MDAT"),
            tfmx_of(
                b"TFMX-SONG ",
                &[empty, (14, &[0x0B, 0x20]), (5120, &[0x8C, 0x26])],
            ),
        ),
        (
            Some("MDAT"),
            tfmx_of(
                b"TFMX-SONG ",
                &[empty, (14, &[0x09, 0x20]), (3876, &[0x93, 0x05])],
            ),
        ),
    ]);
}

// amifilemagic.c tfmxtest: 7-voice songs, by known headers or a trackstep
// command; ST songs by instrument data.
#[test]
fn tfmx_seven_voice_and_st_songs_are_found() {
    let song = |pieces: &[(usize, &[u8])]| tfmx_of(b"TFMX-SONG ", pieces);
    let seven_voices: &[u8] = &[0xEF, 0xFE, 0x00, 0x03, 0xFF, 0x00, 0x00];
    assert_tags(&[
        (
            Some("TFMX7V"),
            song(&[
                (0x0E, &[0x08, 0xB0]),
                (0x140, &[0x00, 0x0B]),
                (0x1D2, &[0x02, 0x00]),
                (0x200, &[0xFF, 0, 0, 0, 0x01, 0xF4, 0xFF, 0x00]),
            ]),
        ),
        (
            Some("TFMX7V"),
            song(&[
                (0x0E, &[0x0A, 0xB0]),
                (0x140, &[0x00, 0x15]),
                (0x1D2, &[0x02, 0x00]),
                (0x200, &[0xEF, 0xFE, 0, 3, 0, 0x0D, 0, 0]),
            ]),
        ),
        (
            Some("TFMX7V"),
            song(&[
                (0x0E, &[0x0B, 0x00]),
                (0x140, &[0x00, 0x16]),
                (0x1D2, &[0x02, 0x00]),
                (0x200, &[0xEF, 0xFE, 0, 3, 0, 0x0D, 0, 0]),
            ]),
        ),
        // Subsong 0's tracksteps run from $800 (unpacked) to $810.
        (
            Some("TFMX7V"),
            song(&[(0x141, &[1]), (0x804, seven_voices)]),
        ),
        (Some("MDAT"), song(&[(0x141, &[1]), (0x810, seven_voices)])),
        // The last subsong slot, $13C: steps from $800 + 2·16.
        (
            Some("TFMX7V"),
            song(&[(0x13D, &[2]), (0x17D, &[3]), (0x820, seven_voices)]),
        ),
        // Packed: tracksteps at the offset given at $1D0.
        (
            Some("TFMX7V"),
            song(&[
                (0x1D0, &[0, 0, 0x09, 0]),
                (0x141, &[1]),
                (0x900, seven_voices),
            ]),
        ),
        // ST: an instrument byte over 63, instruments found through $600.
        (
            Some("MDST"),
            song(&[
                (0x7FC, &[0, 0, 0x07, 0x10]),
                (0x600, &[0, 0, 0x07, 0]),
                (0x70C, &[64]),
            ]),
        ),
        (
            Some("MDAT"),
            song(&[
                (0x7FC, &[0, 0, 0x07, 0x10]),
                (0x600, &[0, 0, 0x07, 0]),
                (0x70C, &[63]),
            ]),
        ),
        // Packed: the table and its end given at $1D8 and $1D4.
        (
            Some("MDST"),
            song(&[
                (0x1D4, &[0, 0, 0x0A, 0x10]),
                (0x1D8, &[0, 0, 0x09, 0]),
                (0x900, &[0, 0, 0x0A, 0]),
                (0xA00, &[64]),
            ]),
        ),
        (Some("MDAT"), song(&[])),
        // A start up to 6 bytes before the file still scans, as in UADE.
        (
            Some("TFMX7V"),
            song(&[
                (0x1D0, &[0xFF, 0xFF, 0xFF, 0xFC]),
                (0x141, &[2]),
                (12, seven_voices),
            ]),
        ),
        // Pro is only UADE's fallback: later rules may still match the
        // song's text.
        (Some("SKT"), song(&[(0x100, b"SKYT")])),
        (Some("RJ"), song(&[(0x26, b"JOSEPH")])),
    ]);
}

/// Sample fields: length (words), finetune, volume, repeat, repeat length.
type SampleFields = [u8; 8];

/// `file` with samples `numbers` given `fields`.
fn with_samples(
    mut file: Vec<u8>,
    numbers: std::ops::Range<usize>,
    fields: SampleFields,
) -> Vec<u8> {
    for number in numbers {
        let at = 42 + 30 * number;
        if let Some(slot) = file.get_mut(at..at + 8) {
            slot.copy_from_slice(&fields);
        }
    }
    file
}

/// A row of pattern data: period, effect, argument.
fn row(period: u16, effect: u8, argument: u8) -> [u8; 4] {
    let [high, low] = period.to_be_bytes();
    [high, low, effect, argument]
}

const SONG_LENGTH_31: usize = 0x3B6;
const RESTART_31: usize = 0x3B7;
const PATTERN_TABLE_31: usize = 0x3B8;
/// Where UADE's pattern scan starts: the marker, 4 bytes before the first pattern row.
const SCAN_31: usize = 0x438;

/// An M.K. module whose pattern table names pattern 1, so one pattern is
/// scanned.
fn protracker(pieces: &[(usize, &[u8])]) -> Vec<u8> {
    file_over(
        0x1000,
        &[(0x438, b"M.K."), (PATTERN_TABLE_31, &[1])],
        pieces,
    )
}

// amifilemagic.c mod32check: markers that decide alone.
#[test]
fn tracker_markers_name_their_tracker() {
    assert_tags(&[
        (Some("MOD_NTKAMP"), marked(b"M&K!")),
        (Some("MOD_NTKAMP"), marked(b"FEST")),
        (Some("MOD"), marked(b"M!K!")),
        (Some("MOD_NTK2"), marked(b"N.T.")),
        // UADE picks AudioSculpture when a .as or .nt file lies beside the
        // module; the core cannot look, so it is always Startrekker.
        (Some("MOD_FLT4"), marked(b"FLT4")),
        (Some("MOD_FLT4"), marked(b"EXO4")),
        (Some("MOD_FLT8"), marked(b"FLT8")),
        (Some("MOD_FLT8"), marked(b"EXO8")),
        (None, file_of(0x43B, &[(0x438, b"M!K")])),
    ]);
}

// amifilemagic.c mod32check: an M.K. module with no effects, loops or
// restart is NoiseTracker 1.x; samples and the pattern table must be sane.
#[test]
fn protracker_modules_need_sane_headers() {
    let sample = |fields: SampleFields| with_samples(protracker(&[]), 30..31, fields);
    assert_tags(&[
        (Some("MOD_NTK"), protracker(&[])),
        // Scanned as a row, as UADE does: ".M.K" reads as effect E4B.
        (Some("MOD_COMP"), protracker(&[(0x438, b".M.K")])),
        (
            Some("MOD_NTK"),
            protracker(&[(PATTERN_TABLE_31 + 127, &[100])]),
        ),
        (None, protracker(&[(PATTERN_TABLE_31 + 127, &[101])])),
        (Some("MOD_NTK"), sample([0, 0, 0, 64, 0, 0, 0, 0])),
        (None, sample([0, 0, 0, 65, 0, 0, 0, 0])),
        (None, sample([0, 0, 16, 0, 0, 0, 0, 0])),
        // A loop past the sample's end: an old tracker counting in bytes.
        (Some("MOD_DOC"), sample([0, 1, 0, 0, 0, 1, 0, 1])),
        (Some("MOD_NTK"), sample([0, 2, 0, 0, 0, 1, 0, 1])),
        // Needs the marker in full.
        (None, file_of(0x43B, &[(0x438, b"M.K")])),
    ]);
}

// amifilemagic.c mod32check: ProTracker by its restart byte $7F or
// extended effects; compatible trackers by other restart values and
// effects.
#[test]
fn protracker_is_told_from_compatible_trackers() {
    let looped = |restart: u8| {
        with_samples(
            protracker(&[(RESTART_31, &[restart])]),
            0..31,
            [0, 0, 0, 0, 0, 0, 0, 1],
        )
    };
    let effect = |at: usize, effect: u8, argument: u8, restart: u8| {
        protracker(&[(at, &row(0, effect, argument)), (RESTART_31, &[restart])])
    };
    let second_row = SCAN_31 + 4;
    assert_tags(&[
        (Some("MOD"), looped(0x7F)),
        (Some("MOD_NTK"), protracker(&[(RESTART_31, &[0x7F])])),
        (Some("MOD_COMP"), protracker(&[(RESTART_31, &[0x80])])),
        // Finetune or E1x-EFx: ProTracker if the restart byte says so.
        (
            Some("MOD_COMP"),
            with_samples(protracker(&[]), 0..1, [0, 0, 15, 0, 0, 0, 0, 0]),
        ),
        (
            Some("MOD"),
            with_samples(
                protracker(&[(RESTART_31, &[0x78])]),
                0..1,
                [0, 0, 1, 0, 0, 0, 0, 0],
            ),
        ),
        (Some("MOD_COMP"), effect(second_row, 0xE, 0x10, 0)),
        (Some("MOD"), effect(second_row, 0xE, 0xF0, 0x7F)),
        (Some("MOD_NTK"), effect(second_row, 0xE, 0x0F, 0)),
        // One-shot samples, with no other sign.
        (
            Some("MOD_COMP"),
            with_samples(protracker(&[]), 0..1, [0, 1, 0, 0, 0, 0, 0, 0]),
        ),
        (Some("MOD_COMP"), effect(second_row, 0x5, 0, 0)),
        (Some("MOD_COMP"), effect(second_row, 0x6, 0, 0)),
        (Some("MOD_COMP"), effect(second_row, 0x7, 0, 0)),
        (Some("MOD_COMP"), effect(second_row, 0x9, 0, 0)),
        (Some("MOD_NTK"), effect(second_row, 0x8, 0, 0)),
        // Speeds over $1F are BPM.
        (Some("MOD_COMP"), effect(second_row, 0xF, 0x20, 0)),
        (Some("MOD_NTK"), effect(second_row, 0xF, 0x1F, 0)),
        // The scan covers one pattern from the marker on.
        (Some("MOD_COMP"), effect(SCAN_31 + 1020, 0x5, 0, 0)),
        (Some("MOD_NTK"), effect(SCAN_31 + 1024, 0x5, 0, 0)),
    ]);
}

// amifilemagic.c mod32check: NoiseTracker 1.2 restarts inside the song
// with one empty sample.
#[test]
fn noisetracker_one_two_restarts_inside_the_song() {
    let song = |restart: u8| {
        with_samples(
            protracker(&[(SONG_LENGTH_31, &[2]), (RESTART_31, &[restart])]),
            1..31,
            [0, 0, 0, 0, 0, 0, 0, 1],
        )
    };
    assert_tags(&[
        (Some("MOD_NTK1"), song(1)),
        (Some("MOD_NTK1"), song(2)),
        (Some("MOD_COMP"), song(3)),
    ]);
}

// amifilemagic.c mod32check: more than one period out of the Amiga's
// range means a PC tracker, unless one is wild enough to be something else.
#[test]
fn pc_periods_mean_a_pc_tracker() {
    let rows = |periods: &[u16]| {
        let rows: Vec<[u8; 4]> = periods.iter().map(|&period| row(period, 0, 0)).collect();
        protracker(&[(SCAN_31 + 4, &rows.concat())])
    };
    assert_tags(&[
        (Some("MOD_PC"), rows(&[100, 900])),
        (Some("MOD_NTK"), rows(&[113, 856])),
        (Some("MOD_NTK"), rows(&[100])),
        (Some("MOD_NTK"), rows(&[100, 900, 56])),
        (Some("MOD_NTK"), rows(&[100, 900, 1713])),
        (Some("MOD_PC"), rows(&[100, 900, 57, 1712])),
    ]);
}

const SONG_LENGTH_15: usize = 0x1D6;
const RESTART_15: usize = 0x1D7;
const PATTERN_TABLE_15: usize = 472;
const PATTERNS_15: usize = 600;

/// A 15-sample module of one pattern and no samples, sized as UADE needs.
fn soundtracker(length: usize, pieces: &[(usize, &[u8])]) -> Vec<u8> {
    file_over(
        length,
        &[(SONG_LENGTH_15, &[1]), (PATTERN_TABLE_15, &[1])],
        pieces,
    )
}

/// The smallest UADE takes: a header, two patterns' worth and 4 bytes.
const SMALLEST_15: usize = 2652;

// amifilemagic.c mod15check: a 15-sample module must be at least the size its
// header gives, and at most 100 bytes more.
#[test]
fn soundtracker_modules_must_fit_their_size() {
    let plain = |length: usize| soundtracker(length, &[]);
    // Two patterns' worth by the table, and 200 bytes of sample.
    let sized =
        |length: usize| with_samples(soundtracker(length, &[]), 0..1, [0, 100, 0, 0, 0, 0, 0, 0]);
    assert_tags(&[
        (Some("MOD15_UST"), plain(SMALLEST_15)),
        (None, plain(SMALLEST_15 - 1)),
        (Some("MOD15_UST"), sized(2848)),
        (None, sized(2847)),
        (Some("MOD15_UST"), sized(2948)),
        (None, sized(2949)),
        (None, soundtracker(SMALLEST_15, &[(SONG_LENGTH_15, &[0])])),
        (
            Some("MOD15_UST"),
            soundtracker(SMALLEST_15, &[(SONG_LENGTH_15, &[0x80])]),
        ),
        (
            None,
            soundtracker(SMALLEST_15, &[(SONG_LENGTH_15, &[0x81])]),
        ),
        (None, soundtracker(SMALLEST_15, &[(0x1F3, &[1])])),
        (
            Some("MOD15_UST"),
            soundtracker(66_136, &[(PATTERN_TABLE_15, &[63])]),
        ),
        (None, soundtracker(67_160, &[(PATTERN_TABLE_15, &[64])])),
        (
            None,
            with_samples(plain(SMALLEST_15), 14..15, [0, 0, 1, 65, 0, 0, 0, 0]),
        ),
        (
            Some("MOD15_UST"),
            with_samples(plain(SMALLEST_15), 14..15, [0, 0, 0, 65, 0, 0, 0, 0]),
        ),
        (
            None,
            soundtracker(
                SMALLEST_15,
                &[
                    (PATTERNS_15 + 4, &row(100, 0, 0)),
                    (PATTERNS_15 + 8, &row(900, 0, 0)),
                ],
            ),
        ),
    ]);
}

// amifilemagic.c mod15check: the Soundtracker by the effects it uses.
#[test]
fn soundtrackers_are_told_by_their_effects() {
    let effects = |list: &[(u8, u8)]| {
        let rows: Vec<[u8; 4]> = list
            .iter()
            .map(|&(effect, argument)| row(0, effect, argument))
            .collect();
        soundtracker(SMALLEST_15, &[(PATTERNS_15 + 4, &rows.concat())])
    };
    assert_tags(&[
        (Some("MOD15_ST-IV"), effects(&[(0x5, 0)])),
        (Some("MOD15_ST-IV"), effects(&[(0x9, 0)])),
        (Some("MOD15_UST"), effects(&[(0xA, 0)])),
        (Some("MOD15_MST"), effects(&[(0xC, 0)])),
        (Some("MOD15"), effects(&[(0xC, 0), (0xA, 0)])),
        (Some("MOD15"), effects(&[(0xC, 0), (0xB, 0)])),
        (Some("MOD15"), effects(&[(0xD, 0)])),
        (Some("MOD15_ST-IV"), effects(&[(0xD, 1)])),
        (Some("MOD15_MST"), effects(&[(0xE, 0x0F)])),
        (Some("MOD15_UST"), effects(&[(0xE, 0x10)])),
        (Some("MOD15_MST"), effects(&[(0xF, 0x20)])),
        (Some("MOD15_MST"), effects(&[(0xF, 0x1F)])),
        (Some("MOD15"), effects(&[(0xC, 0), (0x1, 0x0F)])),
        (Some("MOD15"), effects(&[(0xC, 0), (0x2, 0x0F)])),
        (Some("MOD15_MST"), effects(&[(0xC, 0), (0x2, 0x0E)])),
        (Some("MOD15"), effects(&[(0x1, 0x1E)])),
        (Some("MOD15"), effects(&[(0x2, 0x01)])),
        (Some("MOD15_UST"), effects(&[(0x1, 0x1F)])),
        (Some("MOD15_UST"), effects(&[(0x2, 0x20)])),
        (Some("MOD15"), effects(&[(0x0, 1), (0x0, 1), (0x0, 1)])),
        (Some("MOD15_UST"), effects(&[(0x0, 1), (0x0, 1)])),
    ]);
}

// amifilemagic.c mod15check: with no effects, Master Soundtracker by its
// sample names and loops.
#[test]
fn master_soundtracker_is_told_by_samples() {
    let named = |name: &[u8], restart: u8| {
        soundtracker(SMALLEST_15, &[(20, name), (RESTART_15, &[restart])])
    };
    let all_set = |name: &[u8], restart: u8| {
        with_samples(named(name, restart), 0..15, [0, 0, 0, 1, 0, 0, 0, 1])
    };
    // 4 bytes of sample; the repeat offset counts bytes.
    let looped = |repeat: u8, length: u8| {
        with_samples(
            soundtracker(SMALLEST_15 + 4, &[]),
            0..1,
            [0, 2, 0, 0, 0, repeat, 0, length],
        )
    };
    assert_tags(&[
        (Some("MOD15_MST"), all_set(b"ST-01:", 120)),
        (Some("MOD15_MST"), all_set(b"st-01:", 120)),
        (Some("MOD15_UST"), all_set(b"st-01:", 119)),
        (Some("MOD15_UST"), all_set(b"sT-01:", 120)),
        (Some("MOD15_UST"), all_set(b"ST-01;", 120)),
        // Samples UADE takes for unset: Master only by the restart byte.
        (Some("MOD15_MST"), named(b"ST-01:", 120)),
        (Some("MOD15_UST"), named(b"ST-01:", 0)),
        (Some("MOD15_UST"), looped(2, 1)),
        (Some("MOD15_MST"), looped(3, 1)),
        // A repeat beyond 64 kB.
        (
            Some("MOD15_MST"),
            with_samples(plain_15(), 0..1, [0, 0, 0, 1, 0, 0, 0x80, 0]),
        ),
        (
            Some("MOD15_UST"),
            with_samples(plain_15(), 0..1, [0, 0, 0, 1, 0, 0, 0x7F, 0xFF]),
        ),
    ]);
}

fn plain_15() -> Vec<u8> {
    soundtracker(SMALLEST_15, &[])
}

/// Companion files that record which were asked about; only `present`
/// exists.
struct Recording {
    present: &'static str,
    asked: Vec<String>,
}

impl CompanionFiles for Recording {
    fn load(&mut self, _path: CompanionPath<'_>) -> Option<Vec<u8>> {
        None
    }

    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        self.asked.push(path.to_string());
        path.to_string() == self.present
    }
}

// amifilemagic.c mod32check: Startrekker modules with a synth sound file
// beside them (`has_as_or_nt_file`) are AudioSculpture.
#[test]
fn startrekker_with_a_sound_file_is_audiosculpture() {
    let catalog = PlayerCatalog::parse(
        "AudioSculpture\tprefixes=mod_adsc4,mod_adsc8\nStartrekker\tprefixes=mod_flt4,mod_flt8\n",
    );
    let player = |module: &[u8], present: &'static str| {
        let mut companions = Recording {
            present,
            asked: Vec::new(),
        };
        let name = catalog
            .detect_with_companions(module, "songs/x.mod", &mut companions)
            .map(|detection| detection.player.name().to_owned());
        (name.ok(), companions.asked)
    };
    let in_order = [
        "songs/x.mod.nt",
        "songs/x.mod.NT",
        "songs/x.mod.as",
        "songs/x.mod.AS",
    ];
    let (name, asked) = player(&marked(b"FLT4"), "songs/x.mod.AS");
    assert_eq!(name.as_deref(), Some("AudioSculpture"));
    assert_eq!(asked, in_order);
    let (name, asked) = player(&marked(b"EXO8"), "songs/x.mod.nt");
    assert_eq!(name.as_deref(), Some("AudioSculpture"));
    assert_eq!(asked, ["songs/x.mod.nt"]);
    let (name, asked) = player(&marked(b"FLT8"), "songs/other.nt");
    assert_eq!(name.as_deref(), Some("Startrekker"));
    assert_eq!(asked, in_order);
    // Only Startrekker modules ask.
    let (_, asked) = player(&marked(b"M!K!"), "songs/x.mod.nt");
    assert!(asked.is_empty());
    // In-memory companions answer by their paths.
    let mut in_memory = BTreeMap::from([("songs/x.mod.as".to_owned(), Vec::new())]);
    let sculpted = catalog.detect_with_companions(&marked(b"FLT4"), "songs/x.mod", &mut in_memory);
    assert_eq!(
        sculpted.map(|detection| detection.player.name()).ok(),
        Some("AudioSculpture")
    );
    let plain = catalog.detect(&marked(b"FLT4"), "songs/x.mod");
    assert_eq!(
        plain.map(|detection| detection.player.name()).ok(),
        Some("Startrekker")
    );
}

// Edges of the Custom check: the hunk table's size moves the code, and a
// letter found late moves the tags.
#[test]
fn custom_tags_follow_the_hunk_table() {
    const HUNK: &[u8] = &[0, 0, 3, 0xF3];
    const TAG: &[u8] = &[0x80, 0x00, 0x44, 0x55];
    assert_tags(&[
        // One long of hunk table: code at $20, tags at $40, the last slot.
        (
            Some("CUST"),
            file_of(
                0x100,
                &[
                    (0, HUNK),
                    (0x0B, &[1]),
                    (0x20, b"DELI"),
                    (0x2A, &[0, 0x20]),
                    (0x6C, TAG),
                ],
            ),
        ),
        // "I" alone at $23 past the code: the offset follows it at $2D.
        (
            Some("CUST"),
            file_of(
                0x100,
                &[
                    (0, HUNK),
                    (0x1C + 0x20, b"xxxI"),
                    (0x1C + 0x2A, &[0, 0x40]),
                    (0x1C + 0x48, TAG),
                ],
            ),
        ),
    ]);
}

// Edges of tfmxtest: Metal preview's size check, the 7-voice headers'
// every field, the trackstep bounds, and the ST table's place.
#[test]
fn tfmx_checks_hold_at_their_edges() {
    let empty: (usize, &[u8]) = (16, b"(Empty)         ");
    let preview = |length: usize, word: &[u8]| {
        file_over(
            length,
            &[(0, b"TFMX-SONG "), empty, (14, &[0x09, 0x20]), (3876, word)],
            &[],
        )
    };
    let song = |pieces: &[(usize, &[u8])]| tfmx_of(b"TFMX-SONG ", pieces);
    let seven_voices: &[u8] = &[0xEF, 0xFE, 0x00, 0x03, 0xFF, 0x00, 0x00];
    let mut cases = vec![
        (Some("TFMX1.5"), preview(3977, &[0x93, 0x05])),
        (Some("MDAT"), preview(3978, &[0x93, 0x05])),
        (Some("TFMX1.5"), preview(0x1800, &[0x93, 0x06])),
        // Steps from row 1 of subsong 0: $810 to $820.
        (
            Some("MDAT"),
            song(&[(0x101, &[1]), (0x141, &[2]), (0x804, seven_voices)]),
        ),
        (
            Some("TFMX7V"),
            song(&[(0x101, &[1]), (0x141, &[2]), (0x814, seven_voices)]),
        ),
        // Steps ending at the file's end are skipped.
        (
            Some("MDAT"),
            file_over(
                0x810,
                &[(0, b"TFMX-SONG ")],
                &[(0x141, &[1]), (0x804, seven_voices)],
            ),
        ),
        (
            Some("TFMX7V"),
            file_over(
                0x811,
                &[(0, b"TFMX-SONG ")],
                &[(0x141, &[1]), (0x804, seven_voices)],
            ),
        ),
        // Starting 8 bytes before the file is too far.
        (
            Some("MDAT"),
            song(&[
                (0x1D0, &[0xFF, 0xFF, 0xFF, 0xF8]),
                (0x141, &[2]),
                (12, seven_voices),
            ]),
        ),
        // An instrument in the file's last word still counts.
        (
            Some("MDST"),
            song(&[
                (0x1D4, &[0, 0, 0x18, 0x10]),
                (0x1D8, &[0, 0, 0x09, 0]),
                (0x900, &[0, 0, 0x17, 0xF0]),
                (0x17FC, &[64]),
            ]),
        ),
        // The ST table must start more than 4 bytes before the end.
        (
            Some("MDAT"),
            song(&[
                (0x1D4, &[0, 0, 0x10, 0x10]),
                (0x1D8, &[0, 0, 0x17, 0xFC]),
                (0x17FC, &[0, 0, 0x10, 0]),
                (0x1000, &[64]),
            ]),
        ),
        (
            Some("MDST"),
            song(&[
                (0x1D4, &[0, 0, 0x10, 0x10]),
                (0x1D8, &[0, 0, 0x17, 0xFB]),
                (0x17FB, &[0, 0, 0x10, 0]),
                (0x1000, &[64]),
            ]),
        ),
    ];
    // Each known 7-voice header needs every field.
    let bmwi: [(usize, &[u8]); 5] = [
        (0x0E, &[0x08, 0xB0]),
        (0x140, &[0x00, 0x0B]),
        (0x1D2, &[0x02, 0x00]),
        (0x200, &[0xFF, 0, 0, 0]),
        (0x204, &[0x01, 0xF4, 0xFF, 0x00]),
    ];
    let bc_kid: [(usize, &[u8]); 5] = [
        (0x0E, &[0x0A, 0xB0]),
        (0x140, &[0x00, 0x15]),
        (0x1D2, &[0x02, 0x00]),
        (0x200, &[0xEF, 0xFE, 0, 3]),
        (0x204, &[0, 0x0D, 0, 0]),
    ];
    for header in [bmwi, bc_kid] {
        for missing in 0..header.len() {
            let pieces: Vec<(usize, &[u8])> = header
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != missing)
                .map(|(_, piece)| *piece)
                .collect();
            cases.push((Some("MDAT"), song(&pieces)));
        }
    }
    // BC Kid's two title variants do not mix.
    let mut mixed = bc_kid;
    mixed[1] = (0x140, &[0x00, 0x16]);
    cases.push((Some("MDAT"), song(&mixed)));
    assert_tags(&cases);
}

// Edges of mod32check's header and sample checks.
#[test]
fn protracker_checks_hold_at_their_edges() {
    let sample = |number: usize, fields: SampleFields| {
        with_samples(protracker(&[]), number..number + 1, fields)
    };
    assert_tags(&[
        // A file of the header alone.
        (Some("MOD_NTK"), file_of(1084, &[(0x438, b"M.K.")])),
        // A loop with no offset still counts against the sample's length.
        (Some("MOD_DOC"), sample(0, [0, 1, 0, 0, 0, 0, 0, 2])),
        // As many ProTracker-style samples as old-style ones still pass.
        (
            Some("MOD_NTK"),
            with_samples(
                sample(0, [0, 1, 0, 0, 0, 0, 0, 1]),
                1..2,
                [0, 1, 0, 0, 0, 0, 0, 0],
            ),
        ),
        (
            Some("MOD_NTK"),
            protracker(&[(SCAN_31 + 4, &row(56, 0, 0))]),
        ),
    ]);
}

// Edges of mod15check's sample and effect checks.
#[test]
fn soundtracker_checks_hold_at_their_edges() {
    let sample = |fields: SampleFields| with_samples(plain_15(), 0..1, fields);
    let effect =
        |effects: &[[u8; 4]]| soundtracker(SMALLEST_15, &[(PATTERNS_15 + 4, &effects.concat())]);
    assert_tags(&[
        (Some("MOD15_UST"), sample([0, 0, 1, 64, 0, 0, 0, 0])),
        // Loops reaching 64 KiB, unless the sample is 10000 words or more.
        (Some("MOD15_UST"), sample([0, 0, 0, 1, 0, 1, 0x7F, 0xFF])),
        (Some("MOD15_MST"), sample([0, 0, 0, 1, 0, 2, 0x7F, 0xFF])),
        (
            Some("MOD15_UST"),
            with_samples(
                soundtracker(SMALLEST_15 - 4 + 0x1_0000, &[]),
                0..1,
                [0x80, 0, 0, 0, 0, 2, 0x7F, 0xFF],
            ),
        ),
        // A loop past the sample's end, with no offset.
        (
            Some("MOD15_MST"),
            with_samples(
                soundtracker(SMALLEST_15 + 4, &[]),
                0..1,
                [0, 2, 0, 0, 0, 0, 0, 3],
            ),
        ),
        // One PC period is allowed.
        (Some("MOD15_UST"), effect(&[row(100, 0, 0)])),
        (
            Some("MOD15_MST"),
            effect(&[row(0, 0xC, 0), row(0, 0x1, 0x0E)]),
        ),
        // Pitch bends decide before the samples do.
        (
            Some("MOD15_UST"),
            with_samples(
                effect(&[row(0, 0x1, 0x1F)]),
                0..1,
                [0, 0, 0, 1, 0, 1, 0x80, 0],
            ),
        ),
    ]);
}
