// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! The ProTracker family (`mod32check`, `mod15check`): modules with no
//! signature of their own beyond an optional marker, told apart by what
//! their headers and patterns use. UADE's quirks are kept so files pick the
//! same players as in UADE.

use super::{Content, Magic};

/// Where a module's header puts things.
struct Layout {
    samples: usize,
    pattern_table: usize,
    patterns: usize,
}

const FIFTEEN_SAMPLES: Layout = Layout {
    samples: 15,
    pattern_table: 472,
    patterns: 600,
};

const THIRTY_ONE_SAMPLES: Layout = Layout {
    samples: 31,
    pattern_table: 952,
    patterns: 1084,
};

/// The 31-sample marker; UADE's pattern scan also starts here, 4 bytes
/// before the patterns.
const MARKER: usize = 0x438;

/// UADE refuses 15-sample files under 2648 + 4 bytes: a header, two
/// patterns' worth and 4 bytes of sample.
const SMALLEST_FIFTEEN: usize = 2652;

/// UADE's limit on bytes past a 15-sample module's end.
const SLACK_FIFTEEN: usize = 100;

/// A sample's header.
struct Sample {
    /// Bytes.
    length: usize,
    finetune: u8,
    volume: u8,
    /// As stored: words in 31-sample modules, bytes in older ones.
    repeat: usize,
    /// Bytes.
    repeat_length: usize,
}

fn sample(c: &Content<'_>, number: usize) -> Option<Sample> {
    let at = 42 + 30 * number;
    Some(Sample {
        length: usize::from(c.word(at)?) * 2,
        finetune: c.byte(at + 2)?,
        volume: c.byte(at + 3)?,
        repeat: usize::from(c.word(at + 4)?),
        repeat_length: usize::from(c.word(at + 6)?) * 2,
    })
}

impl Layout {
    fn largest_pattern(&self, c: &Content<'_>) -> Option<u8> {
        c.bytes(self.pattern_table, 128)?.iter().max().copied()
    }

    /// The file size the header gives (`modlentest`); `None` for no
    /// module.
    fn size(&self, c: &Content<'_>) -> Option<usize> {
        let largest = self.largest_pattern(c).filter(|&largest| largest <= 100)?;
        if self.patterns > c.len() {
            return None;
        }
        (0..self.samples).try_fold(
            self.patterns + (usize::from(largest) + 1) * 1024,
            |size, number| Some(size + sample(c, number)?.length),
        )
    }
}

/// What the patterns use (`modparsing`). Effects are counted by UADE's
/// slots: 0-$D the effects themselves (0 only with an argument), $E speed
/// as BPM (F with an argument over $1F), $F plain speed, $10-$1F E0x-EFx.
#[derive(Default)]
struct Patterns {
    counts: [u32; 32],
    /// The largest argument per slot, for slots 0-$D and $F.
    arguments: [u8; 32],
    /// Periods outside the Amiga's range, wild or not.
    odd_periods: u32,
    /// No period so wild that only another tracker would write it.
    tracker_periods: bool,
}

impl Patterns {
    /// Scans `count` patterns from `start`, stopping at the file's end.
    fn scan(c: &Content<'_>, start: usize, count: usize) -> Self {
        let mut patterns = Self {
            tracker_periods: true,
            ..Self::default()
        };
        for index in 0..count * 256 {
            let Some(&[high, low, effect, argument]) = c.bytes(start + 4 * index, 4) else {
                break;
            };
            let period = (usize::from(high & 0x0F) << 8) + usize::from(low);
            // As UADE: the first row is not checked.
            if index > 0 && period > 0 {
                if !(57..=1712).contains(&period) {
                    patterns.odd_periods += 1;
                    patterns.tracker_periods = false;
                } else if !(113..=856).contains(&period) {
                    patterns.odd_periods += 1;
                }
            }
            patterns.count(effect & 0x0F, argument);
        }
        patterns
    }

    fn count(&mut self, effect: u8, argument: u8) {
        let slot = match effect {
            0xE => 0x10 + usize::from(argument >> 4),
            0xF if argument > 0x1F => 0xE,
            _ => usize::from(effect),
        };
        if effect != 0 || argument != 0 {
            if let Some(count) = self.counts.get_mut(slot) {
                *count += 1;
            }
        }
        // E's arguments are not kept. F's argument goes to slot $F, whichever slot counts it.
        let kept = (effect != 0xE).then_some(usize::from(effect));
        if let Some(largest) = kept.and_then(|slot| self.arguments.get_mut(slot)) {
            *largest = (*largest).max(argument);
        }
    }

    fn count_of(&self, slot: usize) -> u32 {
        self.counts.get(slot).copied().unwrap_or(0)
    }

    fn used(&self, slot: usize) -> bool {
        self.count_of(slot) > 0
    }

    fn any_used(&self, slots: std::ops::RangeInclusive<usize>) -> bool {
        slots.into_iter().any(|slot| self.used(slot))
    }

    fn argument(&self, slot: usize) -> u8 {
        self.arguments.get(slot).copied().unwrap_or(0)
    }
}

/// Samples without a loop, by how they say so: ProTracker writes a repeat
/// length of one word, older trackers zero.
#[derive(Default)]
struct Unlooped {
    zero: u32,
    one_word: u32,
}

/// 31-sample modules (`mod32check`).
pub(super) fn thirty_one_samples(c: &Content<'_>) -> Option<Magic> {
    match c.bytes(MARKER, 4)? {
        b"M&K!" | b"FEST" => Some(Magic::Format("MOD_NTKAMP")),
        b"M!K!" => Some(Magic::Format("MOD")),
        b"N.T." => Some(Magic::Format("MOD_NTK2")),
        b"FLT4" | b"EXO4" => Some(startrekker("MOD_ADSC4", "MOD_FLT4")),
        b"FLT8" | b"EXO8" => Some(startrekker("MOD_ADSC8", "MOD_FLT8")),
        b"M.K." | b".M.K" => protracker(c).map(Magic::Format),
        _ => None,
    }
}

/// AudioSculpture keeps its synth sounds in a file beside a Startrekker
/// module (`has_as_or_nt_file`).
fn startrekker(audio_sculpture: &'static str, startrekker: &'static str) -> Magic {
    Magic::Beside {
        suffixes: &[".nt", ".NT", ".as", ".AS"],
        present: audio_sculpture,
        absent: startrekker,
    }
}

/// M.K. modules: ProTracker and the trackers that write its format.
fn protracker(c: &Content<'_>) -> Option<&'static str> {
    let layout = THIRTY_ONE_SAMPLES;
    layout.size(c)?;
    let mut finetuned = false;
    let (mut filled, mut empty) = (Unlooped::default(), Unlooped::default());
    for number in 0..layout.samples {
        let sample = sample(c, number)?;
        if sample.volume > 64 || sample.finetune > 15 {
            return None;
        }
        finetuned |= sample.finetune != 0;
        let repeat = sample.repeat * 2;
        if sample.length > 0 && repeat + sample.repeat_length > sample.length {
            // An old tracker's loop, counted in bytes.
            return Some("MOD_DOC");
        }
        if repeat == 0 {
            match (sample.length > 0, sample.repeat_length) {
                (true, 0) => filled.zero += 1,
                (true, 2) => filled.one_word += 1,
                (true, _) => {}
                (false, 0) => empty.zero += 1,
                (false, _) => empty.one_word += 1,
            }
        }
    }
    // As UADE: one pattern fewer than the table names.
    let patterns = Patterns::scan(c, MARKER, usize::from(layout.largest_pattern(c)?));
    if patterns.odd_periods > 1 && patterns.tracker_periods {
        return Some("MOD_PC");
    }
    let restart = c.byte(0x3B7)?;
    let song_length = c.byte(0x3B6)?;
    if patterns.any_used(0x11..=0x1F) || finetuned {
        return Some(if matches!(restart, 0x7F | 0x78) {
            "MOD"
        } else {
            "MOD_COMP"
        });
    }
    let filled_protracker = filled.zero <= filled.one_word;
    let protracker_samples = filled_protracker && empty.zero <= empty.one_word;
    if restart == 0x7F && protracker_samples {
        return Some("MOD");
    }
    if restart > 0x7F {
        return Some("MOD_COMP");
    }
    let old_samples = filled.zero > filled.one_word && empty.zero > empty.one_word;
    if restart == 0 && old_samples && !patterns.used(0x10) && patterns.odd_periods <= 1 {
        return Some("MOD_COMP");
    }
    if [5, 6, 7, 9].into_iter().any(|slot| patterns.used(slot)) {
        return Some("MOD_COMP");
    }
    if (1..=song_length).contains(&restart)
        && filled_protracker
        && empty.zero == 1
        && empty.one_word >= 1
    {
        return Some("MOD_NTK1");
    }
    if !patterns.used(0xE) && filled_protracker && empty.zero >= empty.one_word {
        return Some("MOD_NTK");
    }
    Some("MOD_COMP")
}

/// 15-sample modules (`mod15check`).
pub(super) fn fifteen_samples(c: &Content<'_>) -> Option<&'static str> {
    let layout = FIFTEEN_SAMPLES;
    if c.len() < SMALLEST_FIFTEEN {
        return None;
    }
    let size = layout.size(c)?;
    if size > c.len() || size + SLACK_FIFTEEN < c.len() {
        return None;
    }
    let song_length = c.byte(0x1D6)?;
    // As UADE: $1F3 lies in the pattern table.
    if !(1..=0x80).contains(&song_length) || c.byte(0x1F3)? == 1 {
        return None;
    }
    let patterns = layout.largest_pattern(c)?.max(1);
    if patterns > 63 {
        return None;
    }
    let (mut silent_empty, mut unlooped_empty) = (0, 0);
    let (mut loop_past_end, mut loop_past_64k) = (0, 0);
    let mut soundtracker_names = 0;
    for number in 0..layout.samples {
        let sample = sample(c, number)?;
        if sample.volume > 64 && sample.finetune != 0 {
            return None;
        }
        if sample.length == 0 {
            silent_empty += u32::from(sample.volume == 0);
            unlooped_empty += u32::from(sample.repeat_length == 0);
        } else if sample.repeat + sample.repeat_length > sample.length {
            loop_past_end += 1;
        }
        if sample.length <= 2 * 9999 && sample.repeat + sample.repeat_length > 0xFFFF {
            loop_past_64k += 1;
        }
        // Names such as "ST-01:".
        let name = 20 + 30 * number;
        let named = (c.has(name, b"ST") || c.has(name, b"st"))
            && c.byte(name + 2) == Some(b'-')
            && c.byte(name + 5) == Some(b':');
        soundtracker_names += u32::from(named);
    }
    let effects = Patterns::scan(c, layout.patterns, usize::from(patterns));
    if effects.odd_periods > 1 && effects.tracker_periods {
        return None;
    }
    if effects.any_used(5..=9) {
        return Some("MOD15_ST-IV");
    }
    if effects.any_used(0xC..=0x10) {
        if effects.used(0xD) && effects.argument(0xD) != 0 {
            return Some("MOD15_ST-IV");
        }
        if effects.used(0xA) || effects.used(0xB) || effects.used(0xD) {
            return Some("MOD15");
        }
        if effects.argument(1) > 0xE || effects.argument(2) > 0xE {
            return Some("MOD15");
        }
        return Some("MOD15_MST");
    }
    // Pitch bends no later tracker would write, or arpeggios.
    let small_bend = |slot| (1..0x1F).contains(&effects.argument(slot));
    if small_bend(1) || small_bend(2) || effects.count_of(0) > 2 {
        return Some("MOD15");
    }
    if effects.used(1) || effects.used(2) {
        return Some("MOD15_UST");
    }
    // No effects: judge by the samples.
    let restart = c.byte(0x1D7)?;
    if soundtracker_names > 0 && silent_empty == 0 && unlooped_empty == 0 && restart == 120 {
        return Some("MOD15_MST");
    }
    if loop_past_end == 0 && loop_past_64k == 0 && (soundtracker_names == 0 || restart != 120) {
        return Some("MOD15_UST");
    }
    Some("MOD15_MST")
}
