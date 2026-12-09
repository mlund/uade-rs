// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Where UADE's own files come from: score, eagleplayer.conf, the players
//! and the data files they read (`ENV:`, `S:`). Built into the binary, or
//! read from a UADE installation or checkout.

use std::path::{Component, Path, PathBuf};

use uade::{CompanionPath, PlayerCatalog};

/// One of UADE's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UadeFile<'a> {
    /// The 68k program that boots a player.
    Score,
    /// A player, by its eagleplayer.conf name.
    Player(&'a str),
    /// An `ENV:` or `S:` file a player reads; other paths are not UADE's.
    PlayerData(CompanionPath<'a>),
}

/// Standard install locations, tried after `--uade-dir`, `$UADE_DIR` and the bundled files.
const STANDARD_DIRECTORIES: [&str; 3] = [
    "/usr/local/share/uade",
    "/opt/homebrew/share/uade",
    "/usr/share/uade",
];

/// Where a score was put: installed next to the conf, or built in a
/// checkout.
const SCORE_PATHS: [&str; 2] = ["score", "amigasrc/score/score"];

/// One place UADE's files can come from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// The score and players built into the binary.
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
        let named = named.map(Source::Directory).or(Some(Source::Bundled));
        let installed = || {
            STANDARD_DIRECTORIES
                .iter()
                .map(PathBuf::from)
                .find(|directory| directory.join("eagleplayer.conf").is_file())
                .map(Source::Directory)
        };
        let source = named.or_else(installed).ok_or(
            "UADE's players not found: pass --uade-dir or set UADE_DIR to a UADE \
             installation or checkout",
        )?;
        Ok(Self { source })
    }

    /// The file's bytes, if it exists.
    pub(crate) fn read(&self, file: UadeFile<'_>) -> Option<Vec<u8>> {
        match &self.source {
            Source::Bundled => bundled::read(file),
            Source::Directory(root) => match directory_path(root, file) {
                Some(path) => std::fs::read(path).ok(),
                // The core speaks its own score's protocol, so a directory
                // without one borrows it.
                None if file == UadeFile::Score => Some(uade::SCORE.to_vec()),
                None => None,
            },
        }
    }

    /// Whether the file exists, without reading it.
    pub(crate) fn exists(&self, file: UadeFile<'_>) -> bool {
        match &self.source {
            Source::Bundled => bundled::exists(file),
            Source::Directory(root) => {
                file == UadeFile::Score || directory_path(root, file).is_some()
            }
        }
    }

    /// The players eagleplayer.conf lists.
    pub(crate) fn catalog(&self) -> Result<PlayerCatalog, String> {
        match &self.source {
            Source::Bundled => Ok(uade::players::Players::all().catalog()),
            Source::Directory(root) => {
                let conf = find_ignoring_case(&root.join("eagleplayer.conf"))
                    .and_then(|path| std::fs::read(path).ok())
                    .ok_or("eagleplayer.conf not found")?;
                Ok(PlayerCatalog::parse(&String::from_utf8_lossy(&conf)))
            }
        }
    }

    /// Names of the players there are files for.
    pub(crate) fn player_names(&self) -> Vec<String> {
        let mut names: Vec<String> = match &self.source {
            Source::Bundled => uade::players::Players::all()
                .iter()
                .map(|player| player.name().to_owned())
                .collect(),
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

/// Where the file lies in a UADE installation or checkout.
fn directory_path(root: &Path, file: UadeFile<'_>) -> Option<PathBuf> {
    let players = root.join("players");
    match file {
        UadeFile::Score => SCORE_PATHS
            .into_iter()
            .map(|candidate| root.join(candidate))
            .find(|path| path.is_file()),
        UadeFile::Player(name) => find_ignoring_case(&players.join(name)),
        UadeFile::PlayerData(CompanionPath::Environment(path)) => {
            find_ignoring_case(&players.join("ENV").join(path))
        }
        UadeFile::PlayerData(CompanionPath::Startup(path)) => {
            find_ignoring_case(&players.join("S").join(path))
        }
        UadeFile::PlayerData(_) => None,
    }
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

/// The score and players built in.
mod bundled {
    use uade::CompanionFiles;
    use uade::players::Players;

    use super::UadeFile;

    pub(super) fn read(file: UadeFile<'_>) -> Option<Vec<u8>> {
        match file {
            UadeFile::Score => Some(uade::SCORE.to_vec()),
            UadeFile::Player(name) => Players::all()
                .get(name)
                .map(|player| player.bytes().to_vec()),
            UadeFile::PlayerData(path) => Players::all().load(path),
        }
    }

    pub(super) fn exists(file: UadeFile<'_>) -> bool {
        match file {
            UadeFile::Score => true,
            UadeFile::Player(name) => Players::all().get(name).is_some(),
            UadeFile::PlayerData(path) => Players::all().exists(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system's temporary one.
    fn scratch(name: &str) -> std::io::Result<PathBuf> {
        let directory =
            std::env::temp_dir().join(format!("uade-rs-files-{}-{name}", std::process::id()));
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
        assert!(find_ignoring_case(Path::new("SRC/Lib.rs")).is_some());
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
