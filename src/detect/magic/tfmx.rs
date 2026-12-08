// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! TFMX (`tfmxtest`): one-file TFHD by its version byte; songs by their
//! header, told apart by known texts, trackstep commands and instrument
//! data. Offsets UADE reads as C `int`s are compared signed, as there.

use super::{Content, Outcome, format};

/// The TFMX rule.
pub(super) fn identify(c: &Content<'_>) -> Outcome {
    const SONG_IDS: [&[u8]; 4] = [
        b"TFMX-SONG ",
        b"TFMX_SONG ",
        b"TFMX \0\0\x01",
        b"tfmxsong\0\0\0\x02",
    ];
    if c.len() <= 0x208 {
        return Outcome::Pass;
    }
    if c.has(0, b"TFHD") {
        return match c.byte(8) {
            Some(1) => format("TFHD1.5"),
            Some(2) => format("TFHDPro"),
            Some(3) => format("TFHD7V"),
            _ => Outcome::Pass,
        };
    }
    if !SONG_IDS.iter().any(|id| c.has(0, id)) {
        return Outcome::Pass;
    }
    if one_text(c) {
        let one = c.long(464) == Some(0) && !pro_with_one_text(c);
        format(if one { "TFMX1.5" } else { "MDAT" })
    } else if seven_voice_header(c) || seven_voice_steps(c) {
        format("TFMX7V")
    } else if st_instruments(c) {
        format("MDST")
    } else {
        // Pro, unless a later rule matches the song's text.
        Outcome::Tentative("MDAT")
    }
}

/// TFMX 1.x songs' first text line, with exceptions UADE collected.
fn one_text(c: &Content<'_>) -> bool {
    const TEXTS: [&[u8]; 6] = [
        b"(Empty)         ",
        b"0/SB Absolute! (",
        b"0=endgegner     ",
        b"                ",
        b"Date : 17.10.90 ",
        b"Date : 14.10.90 ",
    ];
    TEXTS.iter().any(|text| c.has(16, text)) || c.byte(4) == Some(b' ')
}

/// Pro songs UADE knows to carry a 1.x text line: Z-Out's title, Metal
/// Law, Bug Bomber, Metal preview.
fn pro_with_one_text(c: &Content<'_>) -> bool {
    match c.word(14) {
        Some(0x0E60) => true,
        Some(0x0860) => c.word(4644) == Some(0x090C),
        Some(0x0B20) => c.word(5120) == Some(0x8C26),
        // UADE's size check does not match its read here; kept as it is.
        Some(0x0920) => c.len() > 3977 && c.word(3876) == Some(0x9305),
        _ => false,
    }
}

/// 7-voice songs UADE knows by header: BMWi and BC Kid.
fn seven_voice_header(c: &Content<'_>) -> bool {
    let bmwi = c.word(0x0E) == Some(0x08B0)
        && c.word(0x140) == Some(0x000B)
        && c.long(0x200) == Some(0xFF00_0000)
        && c.long(0x204) == Some(0x01F4_FF00);
    let bc_kid = matches!(
        (c.word(0x0E), c.word(0x140)),
        (Some(0x0AB0), Some(0x0015)) | (Some(0x0B00), Some(0x0016))
    ) && c.long(0x200) == Some(0xEFFE_0003)
        && c.long(0x204) == Some(0x000D_0000);
    (bmwi || bc_kid) && c.word(0x1D2) == Some(0x0200)
}

/// A 7-voice trackstep command in any subsong's tracksteps.
fn seven_voice_steps(c: &Content<'_>) -> bool {
    const SEVEN_VOICES: &[u8] = &[0xEF, 0xFE, 0x00, 0x03, 0xFF, 0x00, 0x00];
    // Tracksteps start at the offset given, or $800 when unpacked.
    let steps = c
        .signed(0x1D0)
        .filter(|&offset| offset != 0)
        .unwrap_or(0x800);
    let length = c.signed_len();
    let subsongs: Vec<(i64, i64)> = (0..0x3D)
        .step_by(2)
        .filter_map(|slot| {
            let row = |table: usize| c.word(table + slot).map(i64::from);
            let (start, end) = (row(0x100)? * 16 + steps, row(0x140)? * 16 + steps);
            // An empty slot ends at row 0; outside the file, UADE skips it.
            // UADE also accepts a start up to 6 bytes before byte 0.
            (end != steps && start >= -6 && end < length).then_some((start, end))
        })
        .collect();
    if subsongs.is_empty() {
        return false;
    }
    // One pass over the file, not one per subsong. Steps are words, so only
    // even offsets from a start count.
    c.0.windows(SEVEN_VOICES.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == SEVEN_VOICES)
        .filter_map(|(at, _)| i64::try_from(at).ok())
        .any(|at| {
            subsongs
                .iter()
                .any(|&(start, end)| (start..end).contains(&at) && (at - start) % 2 == 0)
        })
}

/// TFMX ST songs: an instrument byte over 63.
fn st_instruments(c: &Content<'_>) -> bool {
    let (Some(end), Some(table)) = (c.signed(0x1D4), c.long(0x1D8)) else {
        return false;
    };
    // As UADE: compared unsigned here, signed below.
    if usize::try_from(table).map_or(true, |table| table + 4 >= c.len()) {
        return false;
    }
    let (end, table) = if table == 0 {
        // Unpacked: fixed places.
        (c.signed(0x7FC), 0x600)
    } else {
        (Some(end), table)
    };
    let length = c.signed_len();
    let first = usize::try_from(table)
        .ok()
        .and_then(|table| c.signed(table));
    let (Some(end), Some(first)) = (end, first) else {
        return false;
    };
    (first..end)
        .step_by(4)
        // UADE runs 4 bytes past the end; those reads never match here.
        .take_while(|&at| (0..length).contains(&at))
        .filter_map(|at| usize::try_from(at).ok())
        .any(|at| c.byte(at).is_some_and(|byte| byte > 63))
}
