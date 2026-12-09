// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Test-only LHA writer, shared by the library's, the command's and the
//! web crate's tests through `#[path]`.

/// One level-0 archive entry, as LhA writes it.
pub(crate) struct Stored<'a> {
    pub(crate) method: &'a [u8; 5],
    pub(crate) name: &'a [u8],
    pub(crate) data: &'a [u8],
}

impl<'a> Stored<'a> {
    pub(crate) fn file(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            method: b"-lh0-",
            name: name.as_bytes(),
            data,
        }
    }
}

/// A level-0 archive of uncompressed (`-lh0-`) entries.
pub(crate) fn archive(entries: &[Stored<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let mut crc = delharc::crc::Crc16::default();
        crc.digest(entry.data);
        let size = u32::try_from(entry.data.len()).unwrap().to_le_bytes();
        let mut header = Vec::new();
        header.extend(entry.method);
        header.extend(size); // compressed
        header.extend(size); // original
        header.extend([0; 4]); // time
        header.extend([0x20, 0]); // attributes, level
        header.push(u8::try_from(entry.name.len()).unwrap());
        header.extend(entry.name);
        header.extend(crc.sum16().to_le_bytes());
        out.push(u8::try_from(header.len()).unwrap());
        out.push(
            header
                .iter()
                .fold(0_u8, |sum, byte| sum.wrapping_add(*byte)),
        );
        out.extend(header);
        out.extend(entry.data);
    }
    out.push(0);
    out
}
