// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Unpacking LHA archives, the Amiga's usual, in memory.

use std::io::{self, Read};

use crate::collection::RelPath;

/// The most an archive may unpack to. Modules hold a few MiB; this stops a
/// hostile header from claiming gigabytes.
const MAX_UNPACKED: u64 = 256 << 20;

/// A file from an archive.
pub(crate) struct Member {
    pub(crate) path: RelPath,
    pub(crate) data: Vec<u8>,
}

/// Every file in `archive`, in archive order. Directory entries are
/// skipped; their files carry the full path.
///
/// # Errors
/// `InvalidData` on a malformed archive, a bad checksum, an unsupported
/// method, a path that climbs out, or too much data.
pub(crate) fn unpack(archive: &[u8]) -> io::Result<Vec<Member>> {
    let mut reader = delharc::LhaDecodeReader::new(io::Cursor::new(archive)).map_err(invalid)?;
    let mut members = Vec::new();
    let mut total = 0_u64;
    loop {
        let header = reader.header();
        let name = header.parse_pathname_to_str();
        if !header.is_directory() {
            let path = RelPath::sanitized(&name)
                .ok_or_else(|| invalid(format!("unsafe path in archive: {name:?}")))?;
            if !reader.is_decoder_supported() {
                return Err(invalid(format!("{path}: unsupported compression")));
            }
            total = total.saturating_add(header.original_size);
            if total > MAX_UNPACKED {
                return Err(invalid("archive unpacks to too much data"));
            }
            // Capped by the total above.
            let mut data = Vec::with_capacity(usize::try_from(header.original_size).unwrap_or(0));
            reader.read_to_end(&mut data)?;
            reader
                .crc_check()
                .map_err(|error| invalid(format!("{path}: {error}")))?;
            members.push(Member { path, data });
        }
        if !reader.seek_next_file().map_err(invalid)? {
            return Ok(members);
        }
    }
}

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
pub(crate) mod tests;
