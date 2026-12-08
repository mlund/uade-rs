// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Content detection: UADE's `uade_filemagic` (amifilemagic.c), in its
//! order. Each rule either passes, or decides: some rules match a family
//! by an outer test and then find no format, which still ends the search,
//! as C's `else if` chain does.
//!
//! The content is the whole file, as on UADE's play path; its
//! `is_our_file` check sees only the first 64 KiB, so it may disagree on
//! large modules.

mod trackers;

/// What the content says about a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Magic {
    /// A format tag, looked up among eagleplayer.conf prefixes.
    Format(&'static str),
    /// `present` if a file named as the module plus one of `suffixes` lies
    /// beside it, else `absent`: the bytes alone cannot tell.
    Beside {
        suffixes: &'static [&'static str],
        present: &'static str,
        absent: &'static str,
    },
    /// Packed (XPK SQSH); must be unpacked first.
    Packed,
    /// Not music (a WAV file).
    Rejected,
}

/// One step of the search.
enum Outcome {
    /// Not this rule's family: try the next.
    Pass,
    /// This format unless a later rule decides otherwise.
    Tentative(&'static str),
    /// The search ends here, with or without a result.
    Decided(Option<Magic>),
}

/// Bounds-checked reads; bytes past the end never match (C reads past
/// short files into whatever follows).
struct Content<'a>(&'a [u8]);

impl Content<'_> {
    fn byte(&self, offset: usize) -> Option<u8> {
        self.0.get(offset).copied()
    }

    fn bytes(&self, offset: usize, length: usize) -> Option<&[u8]> {
        self.0.get(offset..offset.checked_add(length)?)
    }

    fn has(&self, offset: usize, pattern: &[u8]) -> bool {
        self.bytes(offset, pattern.len()) == Some(pattern)
    }

    fn has_all(&self, pieces: &[(usize, &[u8])]) -> bool {
        pieces
            .iter()
            .all(|(offset, pattern)| self.has(*offset, pattern))
    }

    fn word(&self, offset: usize) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(offset, 2)?.try_into().ok()?))
    }

    fn long(&self, offset: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(offset, 4)?.try_into().ok()?))
    }

    /// A long as C's `int`: UADE's TFMX checks compare some signed.
    fn signed(&self, offset: usize) -> Option<i64> {
        Some(i32::from_be_bytes(self.bytes(offset, 4)?.try_into().ok()?).into())
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    /// UADE's `at < size - margin` is unsigned: a file shorter than `margin`
    /// wraps the subtraction, so every `at` passes. The reads are bounds-checked.
    fn before_end(&self, at: usize, margin: usize) -> bool {
        self.len()
            .checked_sub(margin)
            .is_none_or(|limit| at < limit)
    }

    /// The length, for comparing with signed offsets.
    fn signed_len(&self) -> i64 {
        i64::try_from(self.len()).unwrap_or(i64::MAX)
    }
}

fn format(tag: &'static str) -> Outcome {
    Outcome::Decided(Some(Magic::Format(tag)))
}

/// A rule that decides `magic` when it is found.
fn found(magic: Option<Magic>) -> Outcome {
    magic.map_or(Outcome::Pass, |magic| Outcome::Decided(Some(magic)))
}

const NOTHING: Outcome = Outcome::Decided(None);

/// A rule that decides `magic` when `test` holds.
fn decide(test: bool, magic: Magic) -> Outcome {
    if test {
        Outcome::Decided(Some(magic))
    } else {
        Outcome::Pass
    }
}

/// A rule that matches when `test` holds.
fn when(test: bool, tag: &'static str) -> Outcome {
    decide(test, Magic::Format(tag))
}

/// A family of formats sharing an outer test: once it holds, the chain
/// stops there, with `tag` or with nothing.
fn within(family: bool, tag: Option<&'static str>) -> Outcome {
    if family {
        Outcome::Decided(tag.map(Magic::Format))
    } else {
        Outcome::Pass
    }
}

/// The format `content` is in, as far as its bytes tell.
pub(super) fn identify(content: &[u8]) -> Option<Magic> {
    let content = Content(content);
    let mut fallback = None;
    for rule in RULES {
        match rule(&content) {
            Outcome::Pass => {}
            Outcome::Tentative(tag) => fallback = Some(Magic::Format(tag)),
            Outcome::Decided(magic) => return magic.or(fallback),
        }
    }
    fallback
}

type Rule = fn(&Content<'_>) -> Outcome;

const RULES: &[Rule] = &[
    |c| {
        let wav = c.len() >= WAV_HEADER_LENGTH
            && c.has_all(&[(0, b"RIFF"), (8, b"WAVEfmt "), (36, b"data")]);
        decide(wav, Magic::Rejected)
    },
    |c| found(trackers::thirty_one_samples(c)),
    |c| {
        let digit = |offset| c.byte(offset).is_some_and(|byte| byte.is_ascii_digit());
        let multichannel = (digit(0x438) && digit(0x439) && c.has(0x43A, b"CH"))
            || (digit(0x438) && c.has(0x439, b"CHN"))
            || c.has(0x438, b"TDZ")
            || c.has(0x438, b"OCTA")
            || c.has(0x438, b"CD81");
        when(c.len() > 0x43B && multichannel, "MOD_PC")
    },
    |c| when(c.has(0x2C, b"SCRM"), "S3M"),
    |c| {
        let hippel = c.has_all(&[(0, &[0x60]), (2, &[0x60]), (4, &[0x48, 0xE7])])
            || c.has_all(&[(0, &[0x60]), (2, &[0x60]), (4, &[0x41, 0xFA])])
            || c.has_all(&[(0, &[0x60, 0x00]), (4, &[0x60, 0x00]), (8, &[0x48, 0xE7])])
            || c.has_all(&[
                (0, &[0x60, 0x00]),
                (4, &[0x60, 0x00]),
                (8, &[0x60, 0x00]),
                (12, &[0x60, 0x00]),
                (16, &[0x48, 0xE7]),
            ]);
        when(hippel, "SOG")
    },
    |c| when(c.has(0x348, b".ZADS89."), "MKII"),
    |c| {
        let steve_turner = [0x00, 0x08, 0x10, 0x18]
            .into_iter()
            .all(|offset| c.word(offset) == Some(0x2B7C))
            && c.long(0x20) == Some(0x303C_00FF)
            && c.long(0x24) == Some(0x3200_4EB9)
            && c.word(0x2C) == Some(0x4E75);
        when(steve_turner, "JPO")
    },
    |c| when(sidmon(c), "SID1"),
    |c| {
        let jumps = c.has_all(&[(0, &[0x4E, 0xFA]), (4, &[0x4E, 0xFA]), (8, &[0x4E, 0xFA])]);
        if !(jumps && c.has_all(&[(2, &[0x00]), (6, &[0x06]), (10, &[0x07])])) {
            return Outcome::Pass;
        }
        let tag = if c.has_all(&[(3, &[0x2A]), (7, &[0xFC]), (11, &[0x7C])]) {
            Some("SA_old")
        } else {
            c.has_all(&[(3, &[0x1A]), (7, &[0xC6]), (11, &[0x3A])])
                .then_some("SA")
        };
        within(true, tag)
    },
    |c| {
        let jumps = [0, 4, 8, 0xC]
            .into_iter()
            .all(|offset| c.has(offset, &[0x4E, 0xFA]));
        if !jumps {
            return Outcome::Pass;
        }
        let fred = (0x10..256)
            .step_by(2)
            .any(|at| c.has_all(&[(at, &[0x4E, 0x75, 0x47, 0xFA]), (at + 12, &[0x4E, 0x75])]));
        within(true, fred.then_some("FRED"))
    },
    |c| {
        when(
            c.has(0x16C, b"sa-team 89") && c.has(0x234, b"dynamite89"),
            "MA",
        )
    },
    |c| {
        let packed_sonic_arranger = c.has(0, &[0x00, 0x00, 0x00, 0x28])
            && c.byte(7).is_some_and(|byte| (0x34..=0x64).contains(&byte))
            && c.has(0x20, &[0x21])
            && matches!(c.byte(0x21), Some(0x54 | 0x44))
            && c.has(0x22, &[0xFF, 0xFF]);
        when(packed_sonic_arranger, "SA-P")
    },
    |c| {
        let jumps = [0, 4, 8]
            .into_iter()
            .all(|offset| c.has(offset, &[0x4E, 0xFA]));
        if !jumps {
            return Outcome::Pass;
        }
        let target = c.word(2).map(usize::from);
        let mon = target.is_some_and(|target| {
            c.has_all(&[
                (2 + target, &[0x4B, 0xFA]),
                (6 + target, &[0x08, 0xAD, 0x00, 0x00]),
            ])
        });
        within(true, mon.then_some("MON"))
    },
    |c| {
        let old_mon = c.has_all(&[
            (0, &[0x02, 0x39, 0x00, 0x01]),
            (8, &[0x66, 0x02, 0x4E, 0x75, 0x78, 0x00, 0x18, 0x39]),
        ]);
        when(old_mon, "MON_old")
    },
    |c| {
        if !c.has(0, &[0x48, 0xE7, 0xF1, 0xFE, 0x61, 0x00]) {
            return Outcome::Pass;
        }
        let target = c.word(6).map(usize::from);
        // As C: the target must leave room before the end, or nothing matches.
        let in_range =
            |target: &usize| c.len().checked_sub(17).is_some_and(|limit| *target < limit);
        let whittaker = target.filter(in_range).is_some_and(|target| {
            (0..10)
                .step_by(2)
                .any(|at| c.has(6 + target + at, &[0x47, 0xFA]))
        });
        within(true, whittaker.then_some("DW"))
    },
    |c| {
        let fashion_tracker = c.has_all(&[
            (0, &[0x13, 0xFC, 0x00, 0x40]),
            (8, &[0x4E, 0x71, 0x04, 0x39, 0x00, 0x01]),
            (18, &[0x66, 0xF4, 0x4E, 0x75, 0x48, 0xE7, 0xFF, 0xFE]),
        ]);
        when(fashion_tracker, "EX")
    },
    |c| when(c.has(0x3A, b"SIDMON II"), "SID2"),
    |c| when(c.has(0x28, b"RON_KLAREN"), "CM"),
    |c| when(c.has(0x3E, b"ACTIONAM"), "AST"),
    |c| when(c.has(26, b"V.2"), "BP"),
    |c| when(c.has(26, b"V.3"), "BP3"),
    |c| when(c.has(60, b"SONG"), "SFX13"),
    |c| when(c.has(124, b"SO31"), "SFX20"),
    |c| when(c.has(0x1A, b"EXIT"), "AAM"),
    |c| when(c.has(8, b"EMODEMIC"), "EMOD"),
    |c| when(c.has(4, b" **** Player by Jochen Hippel 1990 **** "), "S7G"),
    |c| {
        if !c.has(0, b"MMD") {
            return Outcome::Pass;
        }
        if !c
            .byte(3)
            .is_some_and(|version| (b'0'..b'4').contains(&version))
        {
            return NOTHING;
        }
        // The song's flags sit 768 bytes into its song info.
        let song_info = c
            .long(8)
            .and_then(|at| usize::try_from(at).ok()?.checked_add(768));
        let flags = song_info.and_then(|at| Some((c.byte(at - 1)?, c.byte(at)?)));
        match flags {
            Some((_, mixing)) if mixing & 0x80 != 0 => format("MMD3"),
            Some((channels, _)) if channels & 0x40 != 0 => format("OCTAMED"),
            Some(_) => format("MED"),
            None => NOTHING,
        }
    },
    tfmx,
    |c| {
        within(
            c.has(0, b"THX"),
            matches!(c.byte(3), Some(0x00 | 0x01)).then_some("AHX"),
        )
    },
    |c| {
        if !c.has(1, b"MUGICIAN") {
            return Outcome::Pass;
        }
        if c.byte(9) == Some(b'2') {
            format("MUG2")
        } else {
            format("MUG")
        }
    },
    |c| when(c.has(0, b"LME\0"), "LME"),
    |c| when(c.has(0, b"PSA\0"), "PSA"),
    |c| {
        let synthesis = c.has(0, b"Synth")
            && c.byte(5)
                .is_some_and(|version| (b'2'..=b'3').contains(&version))
            && c.has(6, b".")
            && c.has(8, &[0]);
        when(synthesis, "SYN")
    },
    |c| when(c.has(0xBC6, b".FNL"), "DM2"),
    // Not the instrument files that go with a song.
    |c| within(c.has(0, b"RJP"), c.has(4, b"SMOD").then_some("RJP")),
    |c| within(c.has(0, b"FORM"), c.has(8, b"SMUS").then_some("SMUS")),
    |c| when(tronic(c), "TRONIC"),
    |c| {
        let aprosys = c.has(0, b"ADRVPACK\0\0\0") && c.byte(11).is_some_and(|byte| byte != 0);
        when(aprosys, "APS")
    },
    |c| when(c.has(0x438, b"PWR."), "PPK"),
    |c| when(c.has(0x100, b"SKYT"), "SKT"),
    |c| when(c.has(0x5B8, b"IT10") || c.has(0x5B8, b"MTN\0"), "ICE"),
    |c| when(c.has(0x3B8, b"KRIS"), "KRIS"),
    |c| id_at(c, 0x00, ID_AT_0000),
    |c| id_at(c, 0x24, ID_AT_0024),
    |c| id_at(c, 0x26, ID_AT_0026),
    |c| {
        let size_matches = c
            .long(4)
            .and_then(|size| usize::try_from(size).ok()?.checked_add(8))
            == Some(c.len());
        let packed = c.has(0, b"XPKF") && size_matches && c.has(8, b"SQSH");
        decide(packed, Magic::Packed)
    },
    |c| found(trackers::fifteen_samples(c).map(Magic::Format)),
    custom,
    |c| {
        if c.byte(12) != Some(0) {
            return Outcome::Pass;
        }
        let patterns = c.byte(13).map(|count| (usize::from(count) + 1) * 14);
        let puma = patterns.is_some_and(|at| c.has_all(&[(80 + at, b"patt"), (87 + at, b" patt")]));
        within(true, puma.then_some("PUMA"))
    },
];

/// RIFF header, format chunk and data chunk id.
const WAV_HEADER_LENGTH: usize = 44;

/// The first id in `ids` found at `offset`; an empty tag is a format UADE
/// deliberately does not detect.
fn id_at(content: &Content<'_>, offset: usize, ids: &[(&[u8], &'static str)]) -> Outcome {
    match ids.iter().find(|(id, _)| content.has(offset, id)) {
        Some((_, "")) => NOTHING,
        Some((_, tag)) => format(tag),
        None => Outcome::Pass,
    }
}

const ID_AT_0000: &[(&[u8], &str)] = &[
    (b"DIGI Booster", "DIGI"),
    (b"OKTASONG", "OKT"),
    (b"SYNTRACKER", "SYNMOD"),
    (b"OBISYNTHPACK", "OSP"),
    (b"SOARV1.0", "SA"),
    (b"AON4", "AON4"),
    (b"AON8", "AON8"),
    (b"ARP.", "MTP2"),
    (b"AmBk", "ABK"),
    (b"FUCO", "BSI"),
    (b"MMU2", "DSS"),
    (b"GLUE", "GLUE"),
    (b"ISM!", "IS"),
    (b"IS20", "IS20"),
    (b"SMOD", "FC13"),
    (b"FC14", "FC14"),
    (b"MMDC", "MMDC"),
    (b"MSOB", "MSO"),
    (b"MODU", "NTP"),
    (b"BeEp", "JAM"),
    (b"ALL ", "DM1"),
    (b"YMST", "YM"),
    (b"AMC ", "AMC"),
    (b"P40A", "P40A"),
    (b"P40B", "P40B"),
    (b"P41A", "P41A"),
    (b"P50A", "P50A"),
    (b"P60A", "P60A"),
    (b"P61A", "P61A"),
    (b"SNT!", "PRU2"),
    (b"MEXX_TP2", "TP2"),
    (b"CPLX_TP3", "TP3"),
    (b"MEXX", "TP1"),
    (b"PM40", "PM40"),
    (b"FC-M", "FC-M"),
    (b"E.M.S. V6.", "EMSV6"),
    (b"MCMD", "MCMD_org"),
    (b"STP3", "STP3"),
    (b"MTM", "MTM"),
    (b"Extended Module:", "XM"),
    (b"MLEDMODL", "ML"),
    (b"FTM", "FTM"),
    (b"MXTX", "MXTX"),
    (b"M1.0", "FUZZ"),
    (b"MSNG", "TPU"),
    (b"YM!", ""),
    (b"ST1.2 ModuleINFO", ""),
    (b"AudioSculpture10", ""),
    (b"MSXS", "MXP"),
    (b"COMP", "NPP"),
    (b"AN COOL", "TCB"),
    (b"TMK", "TMK"),
    (b"PRT", "PRT"),
];

const ID_AT_0024: &[(&[u8], &str)] = &[
    (b"UNCLEART", "DL"),
    (b"DAVELOWE", "DL_deli"),
    (b"J.FLOGEL", "JMF"),
    (b"BEATHOVEN", "BSS"),
    (b"FREDGRAY", "GRAY"),
    (b"H.DAVIES", "HD"),
    (b"RIFFRAFF", "RIFF"),
    (b"!SOPROL!", "SPL"),
    (b"F.PLAYER", "FP"),
    (b"S.PHIPPS", "CORE"),
    (b"DAGLISH!", "BDS"),
];

const ID_AT_0026: &[(&[u8], &str)] = &[(b"JOSEPH", "RJ")];

/// SidMon 1 (`sid1test`): a `lea` to its credit in the first $100 bytes, or
/// code Kyzer found in songs without one.
fn sidmon(c: &Content<'_>) -> bool {
    const LEA_TO_A0: u16 = 0x41FA;
    const CREDITS: [&[u8]; 2] = [
        b" SID-MON BY R.v.VLIET  (c) 1988 ",
        b" Ripped with SCX Ripper ",
    ];
    let credited = (0..=0x100).step_by(2).any(|at| {
        c.word(at) == Some(LEA_TO_A0)
            && c.word(at + 2).is_some_and(|displacement| {
                let credit = at + 2 + usize::from(displacement);
                // As UADE: 32 bytes of margin before the end, even for the shorter credit.
                c.before_end(credit, 32) && CREDITS.iter().any(|text| c.has(credit, text))
            })
    });
    let with_text = c.long(0) == Some(0x08F9_0001)
        && c.long(4) == Some(0x00BB_41FA)
        && matches!(c.word(0x25C), Some(0x4E75 | 0x4E79));
    let without_text = c.word(0) == Some(LEA_TO_A0)
        && c.long(4) == Some(0xD1E8_FFD4)
        && c.word(8) == Some(0x43FA)
        && c.word(12) == Some(0x2288);
    credited || with_text || without_text
}

/// Tronic (`tronictest`): four section sizes lead to a table whose first
/// entry points at the player's signature; both must be even, as the
/// player's own `btst #0` demands.
fn tronic(c: &Content<'_>) -> bool {
    let even_inside =
        |at: usize, reach: usize| (at.is_multiple_of(2) && at + reach < c.len()).then_some(at);
    [2, 6, 10, 14]
        .into_iter()
        .try_fold(0x10, |sum, at| Some(sum + usize::from(c.word(at)?)))
        .and_then(|table| even_inside(table, 2))
        .and_then(|table| even_inside(table + usize::from(c.word(table)?), 8))
        .is_some_and(|entry| c.long(entry + 4) == Some(0x0058_00B0))
}

/// Custom players: a hunk file whose first hunk names Delirium and points
/// at its tags. Any hunk file ends the search, as in UADE.
fn custom(c: &Content<'_>) -> Outcome {
    const TAG: &[u8] = &[0x80, 0x00, 0x44, 0x55];
    if !c.has(0, &[0x00, 0x00, 0x03, 0xF3]) {
        return Outcome::Pass;
    }
    let tagged = c.byte(0x0B).is_some_and(|longs| {
        let code = usize::from(longs) * 4 + 0x1C;
        // As UADE: any one letter of "DELI" in its place ends the search.
        let named = |at: usize| (0..4).any(|n| c.byte(code + at + n) == b"DELI".get(n).copied());
        c.before_end(code, 0x42)
            && (0..0x40)
                .find(|&at| named(at))
                .and_then(|at| c.word(code + at + 10))
                .map(|offset| code + usize::from(offset))
                .is_some_and(|tags| {
                    c.before_end(tags, 0x33) && (0..0x30).step_by(4).any(|n| c.has(tags + n, TAG))
                })
    });
    Outcome::Decided(tagged.then_some(Magic::Format("CUST")))
}

/// TFMX (`tfmxtest`): one-file TFHD by its version byte; songs by their
/// header, then told apart by known texts, trackstep commands and
/// instrument data.
fn tfmx(c: &Content<'_>) -> Outcome {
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
    if tfmx_one_text(c) {
        let one = c.long(464) == Some(0) && !tfmx_pro_with_one_text(c);
        format(if one { "TFMX1.5" } else { "MDAT" })
    } else if tfmx_seven_voice_header(c) || tfmx_seven_voice_steps(c) {
        format("TFMX7V")
    } else if tfmx_st_instruments(c) {
        format("MDST")
    } else {
        // Pro, unless a later rule matches the song's text.
        Outcome::Tentative("MDAT")
    }
}

/// TFMX 1.x songs' first text line, with exceptions UADE collected.
fn tfmx_one_text(c: &Content<'_>) -> bool {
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
fn tfmx_pro_with_one_text(c: &Content<'_>) -> bool {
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
fn tfmx_seven_voice_header(c: &Content<'_>) -> bool {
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
fn tfmx_seven_voice_steps(c: &Content<'_>) -> bool {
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
fn tfmx_st_instruments(c: &Content<'_>) -> bool {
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
