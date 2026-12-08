// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! What a module file says about itself: title, author and samples, for
//! front ends to show. UADE's score reports no author, so this reads the
//! file directly, as UADE's songinfo.c does, choosing the parser by the
//! content check's format.
//!
//! Differences from songinfo.c, on purpose:
//! - Fields keep their full width (MOD titles 20 characters, sample names
//!   22); C's shorter cuts come from its buffer sizes.
//! - A field reaching past the end is absent; C reads past it.
//! - Fixed-width fields need no NUL: C drops a DigiBooster module's
//!   info, or a MOD's, when no NUL follows the title anywhere.
//! - A custom player's whole tag table is searched; C searches half.
//!   Its first readable creator tag is the author, where C lists every
//!   one and stops at a bad one or an unterminated `$VER:`.
//! - One bad Wanted Team string does not hide the others.
//! - Text read up to a NUL must find it within 4 KiB; C reads any length.
//! - A custom player's creator tag of 0 means none, as for Wanted Team;
//!   C prints the player's own code as text.
//! - Finetune is signed: MOD's low nibble as trackers play it, and
//!   DigiBooster's byte as stored; C prints both raw.

mod custom;
mod trackers;
mod wanted_team;

use crate::bytes::Content;
use crate::detect::content_tag;

/// Text and sample details a module file carries. Every field is
/// optional: most formats store only some, many none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModuleInfo {
    /// The song's title.
    pub title: Option<String>,
    /// Who made it: a Wanted Team player's author, or a custom player's
    /// creator tag.
    pub author: Option<String>,
    /// A custom player's `$VER:` string.
    pub version: Option<String>,
    /// Free text: DeltaMusic 2 remarks, or a Wanted Team player's special
    /// info.
    pub remarks: Option<String>,
    /// Song length in positions, as the tracker's header stores it.
    pub positions: Option<u8>,
    /// Samples or instruments in file order, nameless ones included;
    /// musicians often write messages across their names.
    pub samples: Vec<Sample>,
}

/// One sample or instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sample {
    /// Its name; empty if it has none.
    pub name: String,
    /// What a tracker stores about it; `None` where only the name is kept
    /// (AHX instruments).
    pub details: Option<SampleDetails>,
}

/// A tracker sample's header. Lengths are in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SampleDetails {
    /// The sample's length.
    pub length: u32,
    /// Where its loop starts.
    pub loop_start: u32,
    /// How long its loop is.
    pub loop_length: u32,
    /// `0..=64`.
    pub volume: u8,
    /// Fine tuning in eighths of a semitone.
    pub finetune: i8,
}

impl ModuleInfo {
    /// What `module` says about itself; empty for formats with no text and
    /// for files that are not music. Never fails: damaged fields are left
    /// out.
    #[must_use]
    pub fn read(module: &[u8]) -> Self {
        let content = Content(module);
        match content_tag(module) {
            Some("CUST") => custom::read(&content),
            Some("DM2") => Self {
                remarks: terminated(&content, 0x148).and_then(text),
                ..Self::default()
            },
            Some("DIGI") => trackers::digibooster(&content),
            Some("AHX") => trackers::ahx(&content),
            Some(tag) if trackers::FIFTEEN_SAMPLE_TAGS.contains(&tag) => {
                trackers::protracker(&content, &trackers::FIFTEEN_SAMPLES)
            }
            Some(tag) if trackers::THIRTY_ONE_SAMPLE_TAGS.contains(&tag) => {
                trackers::protracker(&content, &trackers::THIRTY_ONE_SAMPLES)
            }
            Some(tag) => wanted_team::read(&content, tag).unwrap_or_default(),
            None => Self::default(),
        }
    }
}

/// Amiga text as a string: up to the first NUL, Latin-1, without control
/// characters, trimmed; `None` if nothing is left.
fn text(bytes: &[u8]) -> Option<String> {
    let decoded: String = bytes
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| char::from(byte))
        .filter(|letter| !letter.is_control())
        .collect();
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// A field of `width` bytes at `at`, as text; `None` if it runs past the
/// end.
fn fixed(content: &Content<'_>, at: usize, width: usize) -> Option<String> {
    content.bytes(at, width).and_then(text)
}

/// Longest text read up to a NUL: far beyond any real title or credit, so
/// a stray pointer cannot pull a whole file into a string.
const LONGEST_TERMINATED: usize = 4096;

/// The bytes from `at` to its NUL; `None` without one within
/// [`LONGEST_TERMINATED`] bytes and before the end.
fn terminated<'a>(content: &Content<'a>, at: usize) -> Option<&'a [u8]> {
    let rest = content.from(at)?;
    let window = rest.get(..LONGEST_TERMINATED).unwrap_or(rest);
    let end = window.iter().position(|&byte| byte == 0)?;
    window.get(..end)
}

#[cfg(test)]
mod tests {
    use super::trackers::{FIFTEEN_SAMPLE_TAGS, THIRTY_ONE_SAMPLE_TAGS};
    use super::wanted_team::PLAYERS;

    // Formats are chosen by the detection tag, so a tag detection never
    // names would leave its parser silently unused.
    #[test]
    fn every_tag_read_is_one_detection_names() {
        let rules = [
            include_str!("detect/magic.rs"),
            include_str!("detect/magic/trackers.rs"),
            include_str!("detect/magic/tfmx.rs"),
        ]
        .concat();
        let wanted_team = PLAYERS.iter().map(|player| player.0);
        let named = ["CUST", "DM2", "DIGI", "AHX"];
        for tag in FIFTEEN_SAMPLE_TAGS
            .iter()
            .chain(THIRTY_ONE_SAMPLE_TAGS)
            .copied()
            .chain(wanted_team)
            .chain(named)
        {
            // A tag, not a byte string such as `b"RIFF"`.
            let quoted = format!("\"{tag}\"");
            let named = rules
                .match_indices(&quoted)
                .any(|(at, _)| !rules.get(..at).is_some_and(|before| before.ends_with('b')));
            assert!(named, "{tag}");
        }
    }
}
