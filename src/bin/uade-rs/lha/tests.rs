// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use super::*;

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

fn names(members: &[Member]) -> Vec<&str> {
    members.iter().map(|member| member.path.as_str()).collect()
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

// Invariant: members keep their relative layout.
#[test]
fn keeps_subdirectories() {
    let bytes = archive(&[
        Stored::file("song.mod", b"m"),
        Stored::file("instruments\\piano.ss", b"p"),
    ]);
    assert_eq!(
        names(&unpack(&bytes).unwrap()),
        ["song.mod", "instruments/piano.ss"]
    );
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
    assert_eq!(names(&unpack(&bytes).unwrap()), ["instruments/piano.ss"]);
}

// Invariant: a bad checksum is an error, never quietly wrong data.
#[test]
fn bad_checksum_is_an_error() {
    let mut bytes = archive(&[Stored::file("song.mod", b"music")]);
    let data = bytes.len() - 2; // the last data byte, before the end marker
    bytes[data] ^= 0xFF;
    let error = unpack(&bytes).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

// Invariant: an unsupported method is an error, never quietly wrong data.
#[test]
fn unsupported_method_is_an_error() {
    let bytes = archive(&[Stored {
        method: b"-lh9-",
        name: b"song.mod",
        data: b"music",
    }]);
    assert!(unpack(&bytes).is_err());
}

// Invariant: unpacking never leaves the archive's directory.
#[test]
fn climbing_out_is_refused_or_flattened() {
    for name in [
        "../evil",
        "music\\..\\..\\evil",
        "DH0:../evil",
        "..",
        "a/../../b",
    ] {
        let bytes = archive(&[Stored::file(name, b"x")]);
        if let Ok(members) = unpack(&bytes) {
            for member in members {
                let path = member.path.as_str();
                assert!(
                    !path.split('/').any(|part| part == ".."),
                    "{name} -> {path}"
                );
            }
        }
    }
}

// Invariant: unpacking never leaves the archive's directory.
#[test]
fn roots_and_volumes_are_dropped() {
    let bytes = archive(&[
        Stored::file("/abs/song.mod", b"a"),
        Stored::file("DH0:music/song.mod", b"b"),
    ]);
    assert_eq!(
        names(&unpack(&bytes).unwrap()),
        ["abs/song.mod", "music/song.mod"]
    );
}

#[test]
fn garbage_is_an_error() {
    assert!(unpack(b"not an archive at all").is_err());
    assert!(unpack(&[]).is_err());
}

#[test]
fn truncated_archive_is_an_error() {
    let bytes = archive(&[Stored::file("song.mod", b"music")]);
    assert!(unpack(&bytes[..bytes.len() - 3]).is_err());
}

// Invariant: every member can be written on any system.
#[test]
fn names_windows_refuses_are_made_storable() {
    let bytes = archive(&[
        Stored::file("mod.what?", b"a"),
        Stored::file("a<b>|c*\"d", b"b"),
        Stored::file("trailing. ", b"c"),
    ]);
    assert_eq!(
        names(&unpack(&bytes).unwrap()),
        ["mod.what_", "a_b__c__d", "trailing"]
    );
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
    let error = unpack(&bytes).err().unwrap();
    assert!(error.to_string().contains("too much"), "{error}");
}
