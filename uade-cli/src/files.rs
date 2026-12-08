// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Where UADE's own files come from: score, eagleplayer.conf, the players
//! and the data files they read (`ENV:`, `S:`). Built into the binary with
//! the `bundled-players` feature (the default) from this repository's copy,
//! or read from a UADE installation or checkout.

use std::path::{Component, Path, PathBuf};

/// One of UADE's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UadeFile<'a> {
    /// The 68k program that boots a player.
    Score,
    /// The player list.
    PlayerConf,
    /// A player, by its eagleplayer.conf name.
    Player(&'a str),
    /// A file under `players/`, e.g. `ENV/EaglePlayer/ahx`; any case.
    PlayerData(&'a str),
}

/// Standard install locations, tried after `--uade-dir`, `$UADE_DIR` and the bundled files.
const STANDARD_DIRECTORIES: [&str; 3] = [
    "/usr/local/share/uade",
    "/opt/homebrew/share/uade",
    "/usr/share/uade",
];

/// Where a score was put: installed next to the conf, or built in a
/// checkout (this repository's layout too).
const SCORE_PATHS: [&str; 2] = ["score", "amigasrc/score/score"];

/// One place UADE's files can come from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// The repository's copy, built into the binary.
    Bundled,
    /// A UADE installation or checkout.
    Directory(PathBuf),
}

/// UADE's files, all from one source so one UADE version supplies them.
#[derive(Debug, Clone)]
pub(crate) struct UadeFiles {
    source: Source,
}

impl UadeFiles {
    /// A directory the user names (`--uade-dir`, else `$UADE_DIR`), else
    /// the bundled files, else a standard installation.
    pub(crate) fn locate(explicit: Option<&Path>) -> Result<Self, String> {
        let named = explicit
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("UADE_DIR").map(PathBuf::from));
        let installed = || {
            STANDARD_DIRECTORIES
                .iter()
                .map(PathBuf::from)
                .find(|directory| directory.join("eagleplayer.conf").is_file())
        };
        let source = named
            .map(Source::Directory)
            .or_else(|| (!bundled::FILES.is_empty()).then_some(Source::Bundled))
            .or_else(|| installed().map(Source::Directory))
            .ok_or(
                "UADE's players not found: pass --uade-dir or set UADE_DIR to a UADE \
                 installation or checkout",
            )?;
        Ok(Self { source })
    }

    /// The file's bytes, if it exists.
    pub(crate) fn read(&self, file: UadeFile<'_>) -> Option<Vec<u8>> {
        match &self.source {
            Source::Bundled => bundled::read(file),
            Source::Directory(root) => read_from_directory(root, file),
        }
    }

    /// Names of the players there are files for.
    pub(crate) fn player_names(&self) -> Vec<String> {
        let mut names = match &self.source {
            Source::Bundled => bundled::player_names(),
            Source::Directory(root) => std::fs::read_dir(root.join("players"))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.path().is_file())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect(),
        };
        names.sort_unstable();
        names
    }
}

/// The file's path in a UADE installation, players' files below `players/`.
fn layout_path(file: UadeFile<'_>) -> String {
    match file {
        UadeFile::Score => SCORE_PATHS[0].to_owned(),
        UadeFile::PlayerConf => "eagleplayer.conf".to_owned(),
        UadeFile::Player(name) | UadeFile::PlayerData(name) => format!("players/{name}"),
    }
}

fn read_from_directory(root: &Path, file: UadeFile<'_>) -> Option<Vec<u8>> {
    let path = match file {
        UadeFile::Score => SCORE_PATHS
            .into_iter()
            .map(|candidate| root.join(candidate))
            .find(|path| path.is_file())?,
        _ => find_ignoring_case(&root.join(layout_path(file)))?,
    };
    std::fs::read(path).ok()
}

/// `path`, any part missing as spelt matched without regard to case, as
/// Amiga file names are.
pub(crate) fn find_ignoring_case(path: &Path) -> Option<PathBuf> {
    path.components()
        .try_fold(PathBuf::new(), |found, component| {
            let exact = found.join(component);
            let Component::Normal(name) = component else {
                return Some(exact);
            };
            if exact.exists() {
                return Some(exact);
            }
            let directory = if found.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &found
            };
            std::fs::read_dir(directory)
                .ok()?
                .flatten()
                .find(|entry| entry.file_name().eq_ignore_ascii_case(name))
                .map(|entry| found.join(entry.file_name()))
        })
}

/// The repository's copy of UADE's files, keyed by their path in an
/// installation; empty without the `bundled-players` feature.
mod bundled {
    use super::{UadeFile, layout_path};

    #[cfg(feature = "bundled-players")]
    include!(concat!(env!("OUT_DIR"), "/bundled.rs"));
    #[cfg(not(feature = "bundled-players"))]
    pub(super) const FILES: &[(&str, &[u8])] = &[];

    pub(super) fn read(file: UadeFile<'_>) -> Option<Vec<u8>> {
        let key = layout_path(file);
        FILES
            .iter()
            .find(|(path, _)| path.eq_ignore_ascii_case(&key))
            .map(|(_, bytes)| bytes.to_vec())
    }

    pub(super) fn player_names() -> Vec<String> {
        FILES
            .iter()
            .filter_map(|(path, _)| path.strip_prefix("players/"))
            .filter(|name| !name.contains('/'))
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system's temporary one.
    fn scratch(name: &str) -> std::io::Result<PathBuf> {
        let directory =
            std::env::temp_dir().join(format!("uade-cli-files-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        Ok(directory)
    }

    #[test]
    fn amiga_names_match_in_any_case() -> std::io::Result<()> {
        let root = scratch("case")?;
        std::fs::create_dir_all(root.join("ENV/EaglePlayer"))?;
        std::fs::write(root.join("ENV/EaglePlayer/ahx.waves"), b"waves")?;
        // Needs the directory scan on case-sensitive file systems.
        let found = find_ignoring_case(&root.join("env/eagleplayer/AHX.Waves"));
        let contents = found.map(std::fs::read).transpose()?;
        assert_eq!(contents, Some(b"waves".to_vec()));
        assert_eq!(find_ignoring_case(&root.join("env/missing")), None);
        // Relative paths start from the working directory (the crate's).
        assert!(find_ignoring_case(Path::new("SRC/Main.rs")).is_some());
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn checkout_and_installed_layouts_both_work() -> std::io::Result<()> {
        let installed = scratch("installed")?;
        std::fs::create_dir_all(installed.join("players"))?;
        std::fs::write(installed.join("score"), b"installed score")?;
        std::fs::write(installed.join("players/AHX"), b"player")?;
        let checkout = scratch("checkout")?;
        std::fs::create_dir_all(checkout.join("amigasrc/score"))?;
        std::fs::write(checkout.join("amigasrc/score/score"), b"built score")?;

        let files = |root: &Path| UadeFiles {
            source: Source::Directory(root.to_path_buf()),
        };
        assert_eq!(
            files(&installed).read(UadeFile::Score),
            Some(b"installed score".to_vec())
        );
        assert_eq!(
            files(&checkout).read(UadeFile::Score),
            Some(b"built score".to_vec())
        );
        assert_eq!(
            files(&installed).read(UadeFile::Player("ahx")),
            Some(b"player".to_vec())
        );
        assert_eq!(files(&installed).player_names(), vec!["AHX".to_owned()]);
        std::fs::remove_dir_all(installed)?;
        std::fs::remove_dir_all(checkout)
    }
}
