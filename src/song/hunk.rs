// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! The one thing the host reads from an AmigaOS hunk executable: how much
//! memory its hunks take once loaded. Score relocates the player itself;
//! the host only needs the size to place the module after it.

use super::BootError;

/// First longword of every loadable hunk file (HUNK_HEADER).
const HUNK_HEADER: u32 = 0x3F3;

/// Size-table entries hold the size in longwords in their low 24 bits, as
/// UADE reads them; the top bits are memory-type flags.
const HUNK_SIZE_MASK: u32 = 0x00FF_FFFF;

/// UADE takes only the low 16 bits of the hunk count.
const HUNK_COUNT_MASK: u32 = 0xFFFF;

/// Bytes the player's hunks occupy once loaded (before score's alignment
/// padding), read from its header's size table.
///
/// # Errors
///
/// Anything but a hunk header with at least one hunk and a complete size
/// table; resident libraries, which no player uses, are refused too.
pub(super) fn loaded_size(player: &[u8]) -> Result<u64, BootError> {
    let mut longs = player
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&bytes| u32::from_be_bytes(bytes));
    let mut next = || longs.next().ok_or(BootError::TruncatedPlayer);

    if next()? != HUNK_HEADER {
        return Err(BootError::PlayerNotHunkFile);
    }
    if next()? != 0 {
        return Err(BootError::PlayerHasResidentLibraries);
    }
    let hunk_count = next()? & HUNK_COUNT_MASK;
    if hunk_count == 0 {
        return Err(BootError::EmptyPlayer);
    }
    // First and last hunk to load: always all of them for a player.
    next()?;
    next()?;
    let mut total = 0;
    for _ in 0..hunk_count {
        total += 4 * u64::from(next()? & HUNK_SIZE_MASK);
    }
    if total == 0 {
        return Err(BootError::EmptyPlayer);
    }
    Ok(total)
}
