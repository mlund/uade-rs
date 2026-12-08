// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Reading module files without trusting them: every read is checked
//! against the end, as UADE's C does not always do.

/// Bounds-checked big-endian reads; bytes past the end never match, where
/// C reads past short files into whatever follows.
pub(crate) struct Content<'a>(pub(crate) &'a [u8]);

impl<'a> Content<'a> {
    pub(crate) fn byte(&self, offset: usize) -> Option<u8> {
        self.0.get(offset).copied()
    }

    pub(crate) fn bytes(&self, offset: usize, length: usize) -> Option<&[u8]> {
        self.0.get(offset..offset.checked_add(length)?)
    }

    /// Everything from `offset` on.
    pub(crate) fn from(&self, offset: usize) -> Option<&'a [u8]> {
        self.0.get(offset..)
    }

    /// Where `pattern` first occurs.
    pub(crate) fn find(&self, pattern: &[u8]) -> Option<usize> {
        self.0
            .windows(pattern.len())
            .position(|bytes| bytes == pattern)
    }

    pub(crate) fn has(&self, offset: usize, pattern: &[u8]) -> bool {
        self.bytes(offset, pattern.len()) == Some(pattern)
    }

    pub(crate) fn has_all(&self, pieces: &[(usize, &[u8])]) -> bool {
        pieces
            .iter()
            .all(|(offset, pattern)| self.has(*offset, pattern))
    }

    pub(crate) fn word(&self, offset: usize) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(offset, 2)?.try_into().ok()?))
    }

    pub(crate) fn long(&self, offset: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(offset, 4)?.try_into().ok()?))
    }

    /// A long as C's `int`: UADE's TFMX checks compare some signed.
    pub(crate) fn signed(&self, offset: usize) -> Option<i64> {
        Some(i32::from_be_bytes(self.bytes(offset, 4)?.try_into().ok()?).into())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// UADE's `at < size - margin` is unsigned: a file shorter than `margin`
    /// wraps the subtraction, so every `at` passes. The reads are bounds-checked.
    pub(crate) fn before_end(&self, at: usize, margin: usize) -> bool {
        self.len()
            .checked_sub(margin)
            .is_none_or(|limit| at < limit)
    }

    /// The length, for comparing with signed offsets.
    pub(crate) fn signed_len(&self) -> i64 {
        i64::try_from(self.len()).unwrap_or(i64::MAX)
    }
}
