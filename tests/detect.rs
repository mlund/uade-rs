//! Format detection: which eagleplayer plays a file, by content first and
//! then by name, as UADE's frontends decide (eagleplayer.c, amifilemagic.c).

#[expect(
    dead_code,
    reason = "shared test helpers; each test binary uses a subset"
)]
mod common;

use common::uade_file;
use proptest::prelude::*;
use uade_core::{DetectedBy, Filter, NotDetected, Panning, PlayerCatalog, PlayerSetting};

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

// amifilemagic.c:1186 only looks for Whittaker's LEA when the
// branch target is below `bufsize - 17`; nearer the end the branch is taken
// with no tag and the name decides.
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

// eagleplayer.c:283 prepends each attribute, and uadeconf.c:216
// walks that list into the options score receives, so C hands a player its
// `epopt=`s last first.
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
// switch (uadecontrol.c:57), so word order does not decide.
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
const TAGS: [&str; 18] = [
    "MOD_PC", "SOG", "JPO", "SA_old", "SA", "MON", "FRED", "MA", "SA-P", "DW", "MMD3", "OCTAMED",
    "MED", "MUG", "MUG2", "SYN", "APS", "ICE",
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
