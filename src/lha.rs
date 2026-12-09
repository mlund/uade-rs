// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Unpacking LHA archives, the Amiga's usual, in memory.
//!
//! Names are left as the archive spells them: a host writing members to
//! disk must make them safe itself.

use std::fmt;
use std::io::{self, Read};

/// The most an archive may unpack to. Modules hold a few MiB; this stops a
/// hostile header from claiming gigabytes.
const MAX_UNPACKED: u64 = 256 << 20;

/// A file from an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The path as the archive spells it, perhaps with a volume (`DH0:`)
    /// or characters some systems refuse.
    pub name: String,
    /// The unpacked contents.
    pub data: Vec<u8>,
}

/// Why [`unpack`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LhaError {
    /// Not an LHA archive, or cut short.
    Malformed,
    /// A member whose data does not match its checksum.
    Corrupt {
        /// The member's name.
        name: String,
    },
    /// A member packed with a method this crate cannot unpack.
    Unsupported {
        /// The member's name.
        name: String,
    },
    /// The members together claim more than any module collection needs.
    TooLarge,
}

impl fmt::Display for LhaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("not an LHA archive, or cut short"),
            Self::Corrupt { name } => write!(f, "{name}: bad checksum"),
            Self::Unsupported { name } => write!(f, "{name}: unsupported compression"),
            Self::TooLarge => f.write_str("archive unpacks to too much data"),
        }
    }
}

impl std::error::Error for LhaError {}

/// Every file in `archive`, in archive order. Directory entries are
/// skipped; their files carry the full path.
///
/// # Errors
/// [`LhaError`] on a malformed archive, a bad checksum, an unsupported
/// method or too much data.
pub fn unpack(archive: &[u8]) -> Result<Vec<Member>, LhaError> {
    let mut reader =
        delharc::LhaDecodeReader::new(io::Cursor::new(archive)).map_err(|_| LhaError::Malformed)?;
    let mut members = Vec::new();
    let mut total = 0_u64;
    loop {
        let header = reader.header();
        if !header.is_directory() {
            let name = header.parse_pathname_to_str();
            if !reader.is_decoder_supported() {
                return Err(LhaError::Unsupported { name });
            }
            total = total.saturating_add(header.original_size);
            if total > MAX_UNPACKED {
                return Err(LhaError::TooLarge);
            }
            // Capped by the total above.
            let mut data = Vec::with_capacity(usize::try_from(header.original_size).unwrap_or(0));
            reader
                .read_to_end(&mut data)
                .map_err(|_| LhaError::Malformed)?;
            if reader.crc_check().is_err() {
                return Err(LhaError::Corrupt { name });
            }
            members.push(Member { name, data });
        }
        if !reader.seek_next_file().map_err(|_| LhaError::Malformed)? {
            return Ok(members);
        }
    }
}

#[cfg(test)]
mod tests;
