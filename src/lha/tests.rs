// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use super::*;

#[path = "../../tests/common/lha_archive.rs"]
mod lha_archive;

use lha_archive::{Stored, archive};

fn names(members: &[Member]) -> Vec<&str> {
    members.iter().map(|member| member.name.as_str()).collect()
}

#[test]
fn unpacks_every_file_in_order() {
    let bytes = archive(&[
        Stored::file("mdat.tune", b"music"),
        Stored::file("smp.tune", b"samples"),
    ]);
    let members = unpack(&bytes).unwrap();
    assert_eq!(names(&members), ["mdat.tune", "smp.tune"]);
    assert_eq!(members[0].data, b"music");
    assert_eq!(members[1].data, b"samples");
}

// Invariant: names are left as the archive spells them; hosts make them safe.
#[test]
fn names_are_kept_as_spelled() {
    let bytes = archive(&[Stored::file("DH0:music/song.mod", b"a")]);
    assert_eq!(names(&unpack(&bytes).unwrap()), ["DH0:music/song.mod"]);
}

#[test]
fn skips_directory_entries() {
    let bytes = archive(&[
        Stored {
            method: b"-lhd-",
            name: b"instruments\\",
            data: b"",
        },
        Stored::file("instruments\\piano.ss", b"p"),
    ]);
    let members = unpack(&bytes).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].data, b"p");
}

// Invariant: a bad checksum is an error, never quietly wrong data.
#[test]
fn bad_checksum_is_an_error() {
    let mut bytes = archive(&[Stored::file("song.mod", b"music")]);
    let data = bytes.len() - 2; // the last data byte, before the end marker
    bytes[data] ^= 0xFF;
    assert_eq!(
        unpack(&bytes),
        Err(LhaError::Corrupt {
            name: "song.mod".to_owned()
        })
    );
}

// Invariant: an unsupported method is an error, never quietly wrong data.
#[test]
fn unsupported_method_is_an_error() {
    let bytes = archive(&[Stored {
        method: b"-lh9-",
        name: b"song.mod",
        data: b"music",
    }]);
    assert_eq!(
        unpack(&bytes),
        Err(LhaError::Unsupported {
            name: "song.mod".to_owned()
        })
    );
}

#[test]
fn garbage_is_an_error() {
    assert_eq!(unpack(b"not an archive at all"), Err(LhaError::Malformed));
    assert_eq!(unpack(&[]), Err(LhaError::Malformed));
}

#[test]
fn truncated_archive_is_an_error() {
    let bytes = archive(&[Stored::file("song.mod", b"music")]);
    assert!(unpack(&bytes[..bytes.len() - 3]).is_err());
}

// Invariant: a header can't make us allocate without bound.
#[test]
fn huge_claimed_sizes_are_refused() {
    let mut bytes = archive(&[Stored::file("song.mod", b"music")]);
    // The original size field, then the header checksum over bytes 2..
    bytes[11..15].copy_from_slice(&u32::MAX.to_le_bytes());
    let length = usize::from(bytes[0]);
    bytes[1] = bytes[2..2 + length]
        .iter()
        .fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    assert_eq!(unpack(&bytes), Err(LhaError::TooLarge));
}
