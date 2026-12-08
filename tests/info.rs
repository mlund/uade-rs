// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! What `ModuleInfo` reads from module files, as UADE's songinfo.c does,
//! with the deliberate differences its docs list.

use proptest::prelude::*;
use uade_core::{ModuleInfo, Sample, SampleDetails};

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

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn names(info: &ModuleInfo) -> Vec<&str> {
    info.samples
        .iter()
        .map(|sample| sample.name.as_str())
        .collect()
}

/// One sample's header: name, then length, finetune, volume, loop start and
/// loop length as a tracker stores them (lengths in words).
fn sample_header(name: &[u8], words: [u16; 3], finetune: u8, volume: u8) -> Vec<u8> {
    let [length, loop_start, loop_length] = words.map(u16::to_be_bytes);
    let mut header = name.to_vec();
    header.resize(22, 0);
    header.extend(length);
    header.extend([finetune, volume]);
    header.extend(loop_start);
    header.extend(loop_length);
    header
}

fn details(info: &ModuleInfo, index: usize) -> Option<SampleDetails> {
    info.samples.get(index).and_then(|sample| sample.details)
}

// songinfo.c process_ptk_mod: title, song length and 31 samples, here at
// their full widths.
#[test]
fn protracker_title_and_samples() {
    let first = sample_header(b"Bass drum by someone!!", [0x1234, 0x10, 0x20], 0x0F, 64);
    let second = sample_header(b"snare", [8, 0, 1], 0x03, 32);
    let module = file_of(
        0x43C,
        &[
            (0, b"Twenty character tit"),
            (0x14, &first),
            (0x14 + 30, &second),
            (0x3B6, &[42]),
            (0x438, b"M!K!"),
        ],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, text("Twenty character tit"));
    assert_eq!(info.positions, Some(42));
    assert_eq!(info.samples.len(), 31);
    assert_eq!(names(&info)[..3], ["Bass drum by someone!!", "snare", ""]);
    let bass =
        details(&info, 0).map(|d| (d.length, d.finetune, d.volume, d.loop_start, d.loop_length));
    assert_eq!(bass, Some((0x2468, -1, 64, 0x20, 0x40)));
    let snare =
        details(&info, 1).map(|d| (d.length, d.finetune, d.volume, d.loop_start, d.loop_length));
    assert_eq!(snare, Some((16, 3, 32, 0, 2)));
    assert_eq!(
        (info.author, info.version, info.remarks),
        (None, None, None)
    );
}

// songinfo.c process_ptk_mod with 15 samples: song length at $1D6.
#[test]
fn soundtracker_fifteen_samples() {
    // One pattern and no sample data: as small as UADE's check allows.
    let module = file_of(
        2652,
        &[
            (0, b"ultimate"),
            (0x14, &sample_header(b"st-01:strings", [0, 0, 1], 0, 0)),
            (0x1D6, &[1]),
            (0x1D8, &[1]),
        ],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, text("ultimate"));
    assert_eq!(info.positions, Some(1));
    assert_eq!(info.samples.len(), 15);
    assert_eq!(names(&info).first(), Some(&"st-01:strings"));
}

// songinfo.c process_digi_mod: title at 610, samples in parallel tables.
#[test]
fn digi_samples() {
    let mut pieces: Vec<(usize, &[u8])> = vec![
        (0, b"DIGI Booster module\0"),
        (47, &[7]),
        (610, b"Digital title"),
        (642, b"lead"),
        (642 + 30, b"pad"),
    ];
    let length = 0x0001_0000_u32.to_be_bytes();
    let loop_start = 0x100_u32.to_be_bytes();
    let loop_length = 0x200_u32.to_be_bytes();
    pieces.extend([
        (176, &length[..]),
        (300, &loop_start[..]),
        (424, &loop_length[..]),
        (548, &[50][..]),
        (579, &[0xFE][..]),
    ]);
    let module = file_of(642 + 0x30 * 0x1E, &pieces);
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, text("Digital title"));
    assert_eq!(info.positions, Some(7));
    assert_eq!(info.samples.len(), 31);
    assert_eq!(names(&info)[..3], ["lead", "pad", ""]);
    let lead =
        details(&info, 0).map(|d| (d.length, d.finetune, d.volume, d.loop_start, d.loop_length));
    assert_eq!(lead, Some((0x1_0000, -2, 50, 0x100, 0x200)));
}

// songinfo.c process_ahx_mod, on a real song: the title, then one name per
// instrument, each after the last one's NUL.
#[test]
fn ahx_title_and_instruments() -> std::io::Result<()> {
    let module = std::fs::read("songs/AHX.Cruisin")?;
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, text("Cruisin"));
    let mut expected = vec!["© PiNk/aBYSs '97"];
    expected.extend([""; 11]);
    assert_eq!(names(&info), expected);
    assert!(info.samples.iter().all(|sample| sample.details.is_none()));
    Ok(())
}

// songinfo.c process_dm2_mod: remarks at $148.
#[test]
fn dm2_remarks() {
    let module = file_of(0xC00, &[(0x148, b"Greetings to all\0"), (0xBC6, b".FNL")]);
    let info = ModuleInfo::read(&module);
    assert_eq!(info.remarks, text("Greetings to all"));
}

/// A Wanted Team module: the markers at $24, pointers `relative` past the
/// second, strings at chunk-relative offsets (the chunk starts at $20).
fn wanted_team(markers: &[u8; 8], relative: usize) -> Vec<u8> {
    let pointers = [0x100_u32, 0x120, 0x140]
        .iter()
        .flat_map(|pointer| pointer.to_be_bytes())
        .collect::<Vec<_>>();
    file_of(
        0x200,
        &[
            (0x24, markers),
            (0x28 + relative, &pointers),
            (0x120, b"Module name\0"),
            (0x140, b"Author name\0"),
            (0x160, b"Special info\0"),
        ],
    )
}

// songinfo.c process_WTWT_mod: each player's markers and table offset.
#[test]
fn wanted_team_strings() {
    let table: [(&[u8; 8], usize); 10] = [
        (b"UNCLEART", 0x28),
        (b"BEATHOVE", 0x1C),
        (b"FREDGRAY", 0x10),
        (b"J.FLOGEL", 0x14),
        (b"!SOPROL!", 0x10),
        (b"H.DAVIES", 24),
        (b"RIFFRAFF", 0x14),
        (b"F.PLAYER", 0x08),
        (b"S.PHIPPS", 0x20),
        (b"DAGLISH!", 0x14),
    ];
    for (markers, relative) in table {
        let module = wanted_team(markers, relative);
        // BSS is detected by "BEATHOVEN": the ninth byte.
        let module = if markers == b"BEATHOVE" {
            file_of(0x200, &[(0, &module), (0x2C, b"N")])
        } else {
            module
        };
        let info = ModuleInfo::read(&module);
        let name = String::from_utf8_lossy(markers);
        assert_eq!(info.title, text("Module name"), "{name}");
        assert_eq!(info.author, text("Author name"), "{name}");
        assert_eq!(info.remarks, text("Special info"), "{name}");
    }
}

// A null pointer marks a missing string; the others are still read.
#[test]
fn wanted_team_strings_may_be_missing() {
    let mut module = wanted_team(b"UNCLEART", 0x28);
    if let Some(pointer) = module.get_mut(0x50..0x54) {
        pointer.copy_from_slice(&[0; 4]);
    }
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, None);
    assert_eq!(info.author, text("Author name"));
}

/// A custom player: one code hunk starting at $20 with the moveq/rts
/// prologue, DELIRIUM, a tag table at +$40 and `version` at +$10.
fn custom(version: &[u8], tags: &[(u32, u32)], strings: &[(usize, &[u8])]) -> Vec<u8> {
    let longs = |values: &[u32]| {
        values
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let header = longs(&[0x3F3, 0, 1, 0, 0, 0x40, 0x3E9, 0x40]);
    let table = longs(
        &tags
            .iter()
            .flat_map(|&(tag, value)| [tag, value])
            .collect::<Vec<_>>(),
    );
    let mut pieces: Vec<(usize, &[u8])> = vec![
        (0, &header),
        (0x20, &[0x70, 0xFF, 0x4E, 0x75]),
        (0x24, b"DELIRIUM"),
        (0x2C, &[0, 0, 0, 0x40]),
        (0x30, version),
        (0x60, &table),
    ];
    let strings: Vec<(usize, &[u8])> = strings.iter().map(|&(at, s)| (0x20 + at, s)).collect();
    pieces.extend(strings);
    file_of(0x120, &pieces)
}

const DTP_CUSTOM_PLAYER: u32 = 0x8000_4455;
const DTP_CREATOR: u32 = 0x8000_445A;

// songinfo.c process_custom: the $VER: string and the DTP_Creator tag.
#[test]
fn custom_version_and_credits() {
    let module = custom(
        b"$VER:  Mega Song 1.2 (1.1.92)\0",
        &[(DTP_CUSTOM_PLAYER, 0), (DTP_CREATOR, 0x80), (0, 0)],
        &[(0x80, b"Music by Somebody\0")],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!(info.version, text("Mega Song 1.2 (1.1.92)"));
    assert_eq!(info.author, text("Music by Somebody"));
}

// C reads only the first half of the tag table; the whole table is read
// here.
#[test]
fn custom_credits_late_in_the_tag_table() {
    let filler = (0x8000_4400, 0);
    let module = custom(
        b"no version\0",
        &[
            (DTP_CUSTOM_PLAYER, 0),
            filler,
            filler,
            filler,
            filler,
            filler,
            (DTP_CREATOR, 0xC0),
            (0, 0),
        ],
        &[(0xC0, b"Late\0")],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!(info.version, None);
    assert_eq!(info.author, text("Late"));
}

// Invariant: a field that runs past the end is absent, never partial.
#[test]
fn truncated_fields_are_absent() {
    // DM2 remarks with no NUL before the end.
    let remarks = [b'R'; 0xBC6 - 0x148];
    let dm2 = file_of(0xBCA, &[(0x148, &remarks), (0xBC6, b".FNL")]);
    assert_eq!(ModuleInfo::read(&dm2), ModuleInfo::default());

    // A Wanted Team pointer past the end.
    let mut module = wanted_team(b"UNCLEART", 0x28);
    if let Some(pointer) = module.get_mut(0x54..0x58) {
        pointer.copy_from_slice(&0x1000_u32.to_be_bytes());
    }
    let info = ModuleInfo::read(&module);
    assert_eq!((info.title.is_some(), info.author), (true, None));

    // Custom credits whose string has no NUL before the end.
    let module = custom(
        b"$VER: v\0",
        &[(DTP_CUSTOM_PLAYER, 0), (DTP_CREATOR, 0xF8), (0, 0)],
        &[(0xF8, b"ABCDEFGH")],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!((info.version, info.author), (text("v"), None));
}

// Invariant: text is printable, trimmed, and empty text is no text.
#[test]
fn text_is_cleaned() {
    let module = file_of(
        0x43C,
        &[
            (0, b"  \x01tit\x7Fle\x9B  "),
            (0x14, b"   "),
            (0x438, b"M!K!"),
        ],
    );
    let info = ModuleInfo::read(&module);
    assert_eq!(info.title, text("title"));
    assert_eq!(names(&info).first(), Some(&""));
    let blank = file_of(0x43C, &[(0, b" \t "), (0x438, b"M!K!")]);
    assert_eq!(ModuleInfo::read(&blank).title, None);
}

// Invariant: formats without text, and files that are not music, give no
// info.
#[test]
fn other_formats_have_no_info() {
    for module in [
        Vec::new(),
        b"just some text".to_vec(),
        file_of(0x400, &[(0, b"OKTASONG")]),
    ] {
        assert_eq!(ModuleInfo::read(&module), ModuleInfo::default());
    }
}

// `Sample` is public for reading; front ends only see what `read` made.
#[test]
fn samples_compare_by_value() {
    let module = file_of(0x43C, &[(0x438, b"M!K!")]);
    let info = ModuleInfo::read(&module);
    let first: Option<&Sample> = info.samples.first();
    assert_eq!(first, info.clone().samples.first());
}

proptest! {
    // Invariant: any bytes read without panicking.
    #[test]
    fn reading_never_panics(module in prop::collection::vec(any::<u8>(), 0..4000)) {
        let _ = ModuleInfo::read(&module);
    }

    // Invariant: corrupting a valid module's fields never panics either.
    #[test]
    fn reading_corrupt_headers_never_panics(
        pointer in any::<u32>(),
        at in 0usize..0x120,
        length in 0usize..0x200,
    ) {
        let mut module = custom(b"$VER: x\0", &[(DTP_CUSTOM_PLAYER, 0), (DTP_CREATOR, 0x80), (0, 0)], &[]);
        if let Some(slot) = module.get_mut(at..at + 4) {
            slot.copy_from_slice(&pointer.to_be_bytes());
        }
        module.truncate(length);
        let _ = ModuleInfo::read(&module);
        let mut team = wanted_team(b"UNCLEART", 0x28);
        if let Some(slot) = team.get_mut(at..at + 4) {
            slot.copy_from_slice(&pointer.to_be_bytes());
        }
        team.truncate(length);
        let _ = ModuleInfo::read(&team);
    }
}

// A creator tag of 0 points at the player's own code: no creator, so a
// later tag names the author.
#[test]
fn custom_creator_zero_is_none() {
    let module = custom(
        b"no version\0",
        &[
            (DTP_CUSTOM_PLAYER, 0),
            (DTP_CREATOR, 0),
            (DTP_CREATOR, 0x80),
            (0, 0),
        ],
        &[(0x80, b"Real author\0")],
    );
    assert_eq!(ModuleInfo::read(&module).author, text("Real author"));
}
