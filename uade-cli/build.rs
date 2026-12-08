// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! With `bundled-players`, builds the repository's copy of UADE's score,
//! eagleplayer.conf and players into the binary, so it runs without a UADE
//! installation.

use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_BUNDLED_PLAYERS").is_none() {
        return Ok(());
    }
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("cargo sets CARGO_MANIFEST_DIR")?,
    );
    let root = manifest.parent().ok_or("uade-cli sits in the workspace")?;
    let mut files = vec![
        ("score".to_owned(), root.join("amigasrc/score/score")),
        ("eagleplayer.conf".to_owned(), root.join("eagleplayer.conf")),
    ];
    let players = root.join("players");
    println!("cargo::rerun-if-changed={}", players.display());
    collect(&players, "players", &mut files)?;

    let mut table = String::from("pub(super) const FILES: &[(&str, &[u8])] = &[\n");
    for (key, path) in &files {
        println!("cargo::rerun-if-changed={}", path.display());
        let path = path
            .to_str()
            .ok_or("the repository path must be valid UTF-8")?;
        writeln!(table, "    ({key:?}, include_bytes!({path:?})),")?;
    }
    table.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(out.join("bundled.rs"), table)?;
    Ok(())
}

/// Every file under `directory`, keyed by its path below `prefix`.
fn collect(
    directory: &Path,
    prefix: &str,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), Box<dyn Error>> {
    let mut entries: Vec<_> = std::fs::read_dir(directory)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF-8 file name")?;
        let key = format!("{prefix}/{name}");
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &key, files)?;
        } else {
            files.push((key, entry.path()));
        }
    }
    Ok(())
}
