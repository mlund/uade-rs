// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! With the `players` feature, generates one `static` per player in `players/`, with its eagleplayer.conf
//! lines and the `ENV:` files it reads, so a host that names one player links
//! only that one.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The `ENV:` files each player reads, found by searching the player
/// binaries for the names. Data files not listed here are served to every
/// player.
const COMPANIONS: &[(&str, &[&str])] = &[
    (
        "AbyssHighestExperience",
        &["ENV/EaglePlayer/ahx", "ENV/EaglePlayer/ahx.waves"],
    ),
    ("EMS-6", &["ENV/EaglePlayer/ems_v6.cfg"]),
    ("JochenHippel-7V", &["ENV/EaglePlayer/EP-Hippel_7V.cfg"]),
    ("MugicianII", &["ENV/EaglePlayer/EP-Mugician_II.cfg"]),
    ("PTK-Prowiz", &["ENV/EaglePlayer/EP-PTK-Prowiz.cfg"]),
    ("TFMX-7V", &["ENV/EaglePlayer/EP-TFMX_7V.cfg"]),
    ("TFMX-Pro", &["ENV/EaglePlayer/EP-TFMX_Pro.cfg"]),
];

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_PLAYERS").is_none() {
        return Ok(());
    }
    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").ok_or("cargo sets CARGO_MANIFEST_DIR")?,
    );
    let players_dir = root.join("players");
    let conf_path = root.join("eagleplayer.conf");
    println!("cargo::rerun-if-changed={}", players_dir.display());
    println!("cargo::rerun-if-changed={}", conf_path.display());

    let mut players = BTreeMap::new();
    let mut data = Vec::new();
    for entry in sorted_entries(&players_dir)? {
        let name = file_name(&entry)?;
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &name, &mut data)?;
        } else {
            players.insert(name, entry.path());
        }
    }

    // Lines keep their place in the file: detection tries players in order.
    let conf = std::fs::read_to_string(&conf_path)?;
    let mut lines: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
    let mut custom = Vec::new();
    for (index, line) in conf.lines().enumerate() {
        // As `PlayerCatalog::parse`: only a line starting with `#` is a comment.
        if line.starts_with('#') {
            continue;
        }
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        if players.contains_key(name) {
            lines.entry(name).or_default().push((index, line));
        } else if name == "custom" {
            // Custom modules carry their own player, so no file is needed.
            custom.push((index, line));
        }
        // Other lines name players UADE does not ship; detecting them
        // would only fail at boot.
    }

    let mut owned = BTreeMap::new();
    for (player, files) in COMPANIONS {
        if !players.contains_key(*player) {
            return Err(format!("companions name a missing player: {player}").into());
        }
        for file in *files {
            if !data.iter().any(|(key, _)| key == file) {
                return Err(format!("{player}'s companion is missing: {file}").into());
            }
            owned.insert(*file, *player);
        }
    }

    let mut out = String::new();
    let mut identifiers = BTreeMap::new();
    for (name, path) in &players {
        let identifier = identifier(name)?;
        if let Some(other) = identifiers.insert(identifier.clone(), name) {
            return Err(format!("{other} and {name} both become {identifier}").into());
        }
        let conf_lines = lines
            .get(name.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let doc = match conf_lines.first() {
            Some((_, line)) => format!(
                "The `{name}` player: `{}`",
                line.split_whitespace().collect::<Vec<_>>().join(" ")
            ),
            None => format!("The `{name}` player, which eagleplayer.conf does not list."),
        };
        writeln!(out, "#[doc = {doc:?}]")?;
        writeln!(
            out,
            "pub static {identifier}: BundledPlayer = BundledPlayer {{"
        )?;
        writeln!(out, "    name: {name:?},")?;
        writeln!(out, "    bytes: include_bytes!({:?}),", utf8(path)?)?;
        write!(out, "    conf: &[")?;
        for (index, line) in conf_lines {
            write!(out, "({index}, {line:?}), ")?;
        }
        writeln!(out, "],")?;
        write!(out, "    companions: &[")?;
        for (key, file) in data
            .iter()
            .filter(|(key, _)| owned.get(key.as_str()) == Some(&name.as_str()))
        {
            write!(out, "({key:?}, include_bytes!({:?})), ", utf8(file)?)?;
        }
        writeln!(out, "],")?;
        writeln!(out, "}};")?;
    }

    let all = identifiers
        .keys()
        .map(|identifier| format!("&{identifier}"));
    write_slice(&mut out, "ALL: &[&BundledPlayer]", all)?;
    let custom = custom
        .iter()
        .map(|(index, line)| format!("({index}, {line:?})"));
    write_slice(&mut out, "CUSTOM_CONF: &[(usize, &str)]", custom)?;
    let shared = data
        .iter()
        .filter(|(key, _)| !owned.contains_key(key.as_str()))
        .map(|(key, file)| Ok(format!("({key:?}, include_bytes!({:?}))", utf8(file)?)))
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    write_slice(&mut out, "SHARED_COMPANIONS: &[(&str, &[u8])]", shared)?;

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(out_dir.join("players.rs"), out)?;
    Ok(())
}

/// Writes `static {declaration} = &[items];`.
fn write_slice(
    out: &mut String,
    declaration: &str,
    items: impl IntoIterator<Item = String>,
) -> std::fmt::Result {
    let items: Vec<String> = items.into_iter().collect();
    writeln!(out, "static {declaration} = &[{}];", items.join(", "))
}

/// `AbyssHighestExperience` → `ABYSS_HIGHEST_EXPERIENCE`,
/// `DeltaMusic1.3` → `DELTA_MUSIC_1_3`, `PTK-Prowiz` → `PTK_PROWIZ`; digits
/// stand apart so `SpeedyA1System` reads `SPEEDY_A_1_SYSTEM`.
fn identifier(name: &str) -> Result<String, Box<dyn Error>> {
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(format!("player name must start with a letter: {name}").into());
    }
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for c in name.chars() {
        let boundary = previous.is_some_and(|p| {
            (p.is_ascii_lowercase() && (c.is_ascii_uppercase() || c.is_ascii_digit()))
                || (p.is_ascii_alphabetic() && c.is_ascii_digit())
                || (p.is_ascii_digit() && c.is_ascii_alphabetic())
        });
        if c.is_ascii_alphanumeric() {
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
        previous = Some(c);
    }
    Ok(out.trim_end_matches('_').to_owned())
}

/// `include_bytes!` takes a string literal, so the path must be text.
fn utf8(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str()
        .ok_or_else(|| "the crate path must be valid UTF-8".into())
}

fn file_name(entry: &std::fs::DirEntry) -> Result<String, Box<dyn Error>> {
    entry
        .file_name()
        .into_string()
        .map_err(|_| "non-UTF-8 file name".into())
}

fn sorted_entries(directory: &Path) -> Result<Vec<std::fs::DirEntry>, Box<dyn Error>> {
    let mut entries: Vec<_> = std::fs::read_dir(directory)?.collect::<Result<_, _>>()?;
    // Hidden files (.DS_Store and the like) are not UADE's.
    entries.retain(|entry| !entry.file_name().to_string_lossy().starts_with('.'));
    entries.sort_by_key(std::fs::DirEntry::file_name);
    Ok(entries)
}

/// Every file under `directory`, keyed by its path below `players/`.
fn collect(
    directory: &Path,
    prefix: &str,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), Box<dyn Error>> {
    for entry in sorted_entries(directory)? {
        let key = format!("{prefix}/{}", file_name(&entry)?);
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &key, files)?;
        } else {
            files.push((key, entry.path()));
        }
    }
    Ok(())
}
