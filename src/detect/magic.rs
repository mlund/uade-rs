//! Content detection: UADE's `uade_filemagic` (amifilemagic.c), in its
//! order. Each rule either passes, or decides: some rules match a family
//! by an outer test and then find no format, which still ends the search,
//! as C's `else if` chain does.
//!
//! Not ported yet (they pass, so a later rule may match a file UADE would
//! give them): the ProTracker-family and 15-sample module heuristics, SID1,
//! TFMX, Tronic and Custom player checks.

/// What the content says about a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Magic {
    /// A format tag, looked up among eagleplayer.conf prefixes.
    Format(&'static str),
    /// Packed (XPK SQSH); must be unpacked first.
    Packed,
    /// Not music (a WAV file).
    Rejected,
}

/// One step of the search.
enum Outcome {
    /// Not this rule's family: try the next.
    Pass,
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

    fn has(&self, offset: usize, pattern: &[u8]) -> bool {
        offset
            .checked_add(pattern.len())
            .and_then(|end| self.0.get(offset..end))
            .is_some_and(|bytes| bytes == pattern)
    }

    fn has_all(&self, pieces: &[(usize, &[u8])]) -> bool {
        pieces
            .iter()
            .all(|(offset, pattern)| self.has(*offset, pattern))
    }

    fn word(&self, offset: usize) -> Option<u16> {
        let bytes = self.0.get(offset..offset.checked_add(2)?)?;
        Some(u16::from_be_bytes(bytes.try_into().ok()?))
    }

    fn long(&self, offset: usize) -> Option<u32> {
        let bytes = self.0.get(offset..offset.checked_add(4)?)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

fn format(tag: &'static str) -> Outcome {
    Outcome::Decided(Some(Magic::Format(tag)))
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
    RULES
        .iter()
        .find_map(|rule| match rule(&content) {
            Outcome::Pass => None,
            Outcome::Decided(magic) => Some(magic),
        })
        .flatten()
}

type Rule = fn(&Content<'_>) -> Outcome;

const RULES: &[Rule] = &[
    |c| {
        let wav = c.len() >= WAV_HEADER_LENGTH
            && c.has_all(&[(0, b"RIFF"), (8, b"WAVEfmt "), (36, b"data")]);
        decide(wav, Magic::Rejected)
    },
    // Part D: mod32check (ProTracker family at $438).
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
    // Part D: sid1test.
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
        // As C: the target must leave room before the end, or nothing.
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
    // Part D: tfmxtest.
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
    // Part D: tronictest.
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
    // Part D: mod15check, then the Custom player check (a hunk file with
    // Delirium tags).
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
