// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Amiga paths players ask for, resolved as UADE resolves them
//! (`uade_find_amiga_file`, unixsupport.c).

use uade_core::CompanionPath;

#[test]
fn volumes_map_as_uade_maps_them() {
    use CompanionPath::{Environment, Instrument, Module, Startup};
    assert_eq!(
        CompanionPath::parse("ENV:EaglePlayer/ahx"),
        Some(Environment("EaglePlayer/ahx"))
    );
    assert_eq!(CompanionPath::parse("env:x"), Some(Environment("x")));
    assert_eq!(CompanionPath::parse("s:startup"), Some(Startup("startup")));
    assert_eq!(
        CompanionPath::parse("Instruments:piano"),
        Some(Instrument("piano"))
    );
    assert_eq!(
        CompanionPath::parse("/songs/smp.tune"),
        Some(Module("/songs/smp.tune"))
    );
    assert_eq!(
        CompanionPath::parse("../songs/smp.tune"),
        Some(Module("../songs/smp.tune"))
    );
    assert_eq!(
        CompanionPath::parse(r"C:\mods\smp.tune"),
        Some(Module(r"C:\mods\smp.tune"))
    );
    assert_eq!(CompanionPath::parse("DH0:anything"), None);
    // Amiga's own C: (commands) is not a drive letter.
    assert_eq!(CompanionPath::parse("C:dir"), None);
}

// Invariant: a volume path never leaves its directory.
#[test]
fn volume_paths_cannot_climb_out() {
    assert_eq!(CompanionPath::parse("ENV:../../etc/passwd"), None);
    assert_eq!(CompanionPath::parse(r"Instruments:..\secret"), None);
    assert_eq!(CompanionPath::parse("S:a/../b"), None);
}

#[test]
fn paths_print_in_amiga_form() {
    for path in [
        "ENV:EaglePlayer/ahx",
        "S:x",
        "Instruments:piano",
        "songs/smp.x",
    ] {
        assert_eq!(
            CompanionPath::parse(path).map(|path| path.to_string()),
            Some(path.to_owned())
        );
    }
    assert_eq!(
        CompanionPath::parse("env:x").map(|path| path.to_string()),
        Some("ENV:x".to_owned())
    );
}
