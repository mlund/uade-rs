// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Custom players carry a version string and DeliTracker tags, among
//! them the creator (songinfo.c `process_custom`).

use super::{ModuleInfo, terminated, text};
use crate::bytes::Content;

/// `moveq #-1,d0 / rts`: a custom player's first code, so it does nothing
/// if run.
const PROLOGUE: &[u8] = &[0x70, 0xFF, 0x4E, 0x75];
const DTP_CREATOR: u32 = 0x8000_445A;
const TAG_DONE: u32 = 0;

/// The version and creator, offsets counted from the prologue as UADE
/// counts them.
pub(super) fn read(c: &Content<'_>) -> ModuleInfo {
    let Some(hunk) = c.find(PROLOGUE) else {
        return ModuleInfo::default();
    };
    if !(c.has(hunk + 4, b"DELIRIUM") || c.has(hunk + 4, b"EPPLAYER")) {
        return ModuleInfo::default();
    }
    let version = terminated(c, hunk + 21)
        .filter(|_| c.has(hunk + 16, b"$VER:"))
        .and_then(text);
    ModuleInfo {
        version,
        author: creator(c, hunk),
        ..ModuleInfo::default()
    }
}

/// The first creator tag's text in the tag table the hunk points to.
fn creator(c: &Content<'_>, hunk: usize) -> Option<String> {
    let table = hunk.checked_add(usize::try_from(c.long(hunk + 12)?).ok()?)?;
    // Bounded, so stepping cannot overflow a 32-bit usize.
    (table..c.len())
        .step_by(8)
        .map_while(|entry| Some((c.long(entry)?, c.long(entry + 4)?)))
        .take_while(|&(tag, _)| tag != TAG_DONE)
        .filter(|&(tag, _)| tag == DTP_CREATOR)
        // Zero would point at the prologue: no creator.
        .filter(|&(_, value)| value != 0)
        .find_map(|(_, value)| {
            let at = hunk.checked_add(usize::try_from(value).ok()?)?;
            terminated(c, at).and_then(text)
        })
}
