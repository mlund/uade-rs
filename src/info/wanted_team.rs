// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Wanted Team's players keep pointers to a module name, author and
//! special info after their two markers (songinfo.c `process_WTWT_mod`).

use super::{ModuleInfo, terminated, text};
use crate::bytes::Content;

/// Each format's markers, and where its pointers lie past the second.
pub(super) const PLAYERS: &[(&str, &[u8; 4], &[u8; 4], usize)] = &[
    ("DL", b"UNCL", b"EART", 0x28),
    ("BSS", b"BEAT", b"HOVE", 0x1C),
    ("GRAY", b"FRED", b"GRAY", 0x10),
    ("JMF", b"J.FL", b"OGEL", 0x14),
    ("SPL", b"!SOP", b"ROL!", 0x10),
    ("HD", b"H.DA", b"VIES", 24),
    ("RIFF", b"RIFF", b"RAFF", 0x14),
    ("FP", b"F.PL", b"AYER", 0x08),
    ("CORE", b"S.PH", b"IPPS", 0x20),
    ("BDS", b"DAGL", b"ISH!", 0x14),
];

/// The strings, if `tag` is a Wanted Team format and its markers are there.
pub(super) fn read(c: &Content<'_>, tag: &str) -> Option<ModuleInfo> {
    let &(_, first, second, pointers) = PLAYERS.iter().find(|player| player.0 == tag)?;
    // As UADE: the first marker anywhere, the second right after it.
    let found = c.find(first)?;
    let second_at = found + first.len();
    if !c.has(second_at, second) {
        return None;
    }
    // Pointers count from the chunk, which starts with the instruction
    // before the markers; zero means no string.
    let chunk = found.checked_sub(4)?;
    let table = second_at + pointers;
    let string = |slot: usize| {
        let pointer = usize::try_from(c.long(table + 4 * slot)?).ok()?;
        let at = chunk.checked_add(pointer).filter(|_| pointer != 0)?;
        terminated(c, at).and_then(text)
    };
    Some(ModuleInfo {
        title: string(0),
        author: string(1),
        remarks: string(2),
        ..ModuleInfo::default()
    })
}
