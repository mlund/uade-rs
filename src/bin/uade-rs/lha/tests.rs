// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use super::*;

#[path = "../../../../tests/common/lha_archive.rs"]
mod lha_archive;

pub(crate) use lha_archive::{Stored, archive};

fn names(members: &[Member]) -> Vec<&str> {
    members.iter().map(|member| member.path.as_str()).collect()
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

// Invariant: a disk's files stay together under their names, so suffixes
// and companions still match, when dropping volumes would merge names.
#[test]
fn volumes_become_folders_only_when_dropping_them_clashes() {
    let bytes = archive(&[
        Stored::file("DF0:x", b"1"),
        Stored::file("DF1:X", b"2"),
        Stored::file("DF1:y", b"3"),
    ]);
    assert_eq!(names(&unpack(&bytes).unwrap()), ["DF0/x", "DF1/X", "DF1/y"]);
}

// Invariant: keeping a volume as a folder never leaves the archive's
// directory.
#[test]
fn a_volume_kept_as_a_folder_cannot_climb_out() {
    let bytes = archive(&[Stored::file("DF0:x", b"1"), Stored::file("DF1:../x", b"2")]);
    if let Ok(members) = unpack(&bytes) {
        for member in members {
            assert!(!member.path.as_str().split('/').any(|part| part == ".."));
        }
    }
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

#[test]
fn library_refusals_are_invalid_data() {
    let error = unpack(b"not an archive at all").err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}
