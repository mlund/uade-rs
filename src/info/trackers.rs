// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Trackers keep a title and a table of sample headers (songinfo.c
//! `process_ptk_mod`, `process_digi_mod`); AHX keeps a title and
//! instrument names (`process_ahx_mod`).

use super::{ModuleInfo, Sample, SampleDetails, fixed, terminated, text};
use crate::bytes::Content;

/// Formats songinfo.c reads as 15-sample trackers.
pub(super) const FIFTEEN_SAMPLE_TAGS: &[&str] = &["MOD15", "MOD15_UST", "MOD15_MST", "MOD15_ST-IV"];

/// Formats songinfo.c reads as 31-sample trackers.
pub(super) const THIRTY_ONE_SAMPLE_TAGS: &[&str] = &[
    "MOD",
    "MOD_DOC",
    "MOD_NTK",
    "MOD_NTK1",
    "MOD_NTK2",
    "MOD_FLT4",
    "MOD_FLT8",
    "MOD_ADSC4",
    "MOD_ADSC8",
    "MOD_COMP",
    "MOD_NTKAMP",
    "PPK",
    "MOD_PC",
    "ICE",
];

const TITLE_WIDTH: usize = 20;
const SAMPLE_HEADERS: usize = 0x14;
const SAMPLE_HEADER_LENGTH: usize = 30;
const SAMPLE_NAME_WIDTH: usize = 22;

/// Where a tracker's header differs with its sample count.
pub(super) struct Tracker {
    samples: usize,
    song_length: usize,
    /// UADE reads the song length only from a file this long.
    header_end: usize,
}

pub(super) const FIFTEEN_SAMPLES: Tracker = Tracker {
    samples: 15,
    song_length: 0x1D6,
    header_end: 0x1DA,
};

pub(super) const THIRTY_ONE_SAMPLES: Tracker = Tracker {
    samples: 31,
    song_length: 0x3B6,
    header_end: 0x43C,
};

/// A ProTracker-style module.
pub(super) fn protracker(c: &Content<'_>, tracker: &Tracker) -> ModuleInfo {
    let headers_end = SAMPLE_HEADERS + tracker.samples * SAMPLE_HEADER_LENGTH;
    let samples = if c.len() >= headers_end {
        (0..tracker.samples)
            .filter_map(|number| tracker_sample(c, SAMPLE_HEADERS + number * SAMPLE_HEADER_LENGTH))
            .collect()
    } else {
        Vec::new()
    };
    ModuleInfo {
        title: fixed(c, 0, TITLE_WIDTH),
        positions: c
            .byte(tracker.song_length)
            .filter(|_| c.len() >= tracker.header_end),
        samples,
        ..ModuleInfo::default()
    }
}

/// A sample named by the field at `name_at`, if its `details` could be read.
fn sample(
    c: &Content<'_>,
    name_at: usize,
    width: usize,
    details: Option<SampleDetails>,
) -> Option<Sample> {
    Some(Sample {
        name: fixed(c, name_at, width).unwrap_or_default(),
        details: Some(details?),
    })
}

/// One sample header: a name, then words for length, finetune and volume
/// bytes, and loop words; word counts become bytes.
fn tracker_sample(c: &Content<'_>, at: usize) -> Option<Sample> {
    let field = at + SAMPLE_NAME_WIDTH;
    let bytes = |offset| c.word(field + offset).map(|words| u32::from(words) * 2);
    let details = (|| {
        Some(SampleDetails {
            length: bytes(0)?,
            loop_start: bytes(4)?,
            loop_length: bytes(6)?,
            volume: c.byte(field + 3)?,
            // The low nibble, signed: -8 to 7.
            finetune: (c.byte(field + 2)? << 4).cast_signed() >> 4,
        })
    })();
    sample(c, at, SAMPLE_NAME_WIDTH, details)
}

const DIGI_SAMPLES: usize = 31;
const DIGI_NAMES: usize = 642;
const DIGI_NAME_WIDTH: usize = 30;
/// songinfo.c's minimum: room for 48 names, more than the 31 there are.
const DIGI_SMALLEST: usize = DIGI_NAMES + 0x30 * DIGI_NAME_WIDTH;

/// DigiBooster: a 32-byte title at 610 and samples in parallel tables.
pub(super) fn digibooster(c: &Content<'_>) -> ModuleInfo {
    if c.len() < DIGI_SMALLEST {
        return ModuleInfo::default();
    }
    let samples = (0..DIGI_SAMPLES)
        .filter_map(|number| {
            let long = |table: usize| c.long(table + 4 * number);
            let details = (|| {
                Some(SampleDetails {
                    length: long(176)?,
                    loop_start: long(300)?,
                    loop_length: long(424)?,
                    volume: c.byte(548 + number)?,
                    finetune: c.byte(579 + number)?.cast_signed(),
                })
            })();
            sample(
                c,
                DIGI_NAMES + number * DIGI_NAME_WIDTH,
                DIGI_NAME_WIDTH,
                details,
            )
        })
        .collect();
    ModuleInfo {
        title: fixed(c, 610, 32),
        positions: c.byte(47),
        samples,
        ..ModuleInfo::default()
    }
}

/// AHX: the title where the header points, then one name per instrument,
/// each starting after the last one's NUL.
pub(super) fn ahx(c: &Content<'_>) -> ModuleInfo {
    let Some((first, count)) = c.word(4).zip(c.byte(12)) else {
        return ModuleInfo::default();
    };
    let mut at = usize::from(first);
    let Some(title) = terminated(c, at) else {
        return ModuleInfo::default();
    };
    at += title.len() + 1;
    let mut samples = Vec::new();
    for _ in 0..count {
        let Some(name) = terminated(c, at) else {
            break;
        };
        at += name.len() + 1;
        samples.push(Sample {
            name: text(name).unwrap_or_default(),
            details: None,
        });
    }
    ModuleInfo {
        title: text(title),
        samples,
        ..ModuleInfo::default()
    }
}
