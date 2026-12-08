// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Files a player asks for besides its module, on disk: `ENV:` and `S:`
//! from UADE's files, `Instruments:` next to the module, and paths built
//! from the module's own path. The core decides which is which.

use std::path::{Path, PathBuf};

use uade_core::{CompanionFiles, CompanionPath};

use crate::files::{UadeFile, UadeFiles, find_ignoring_case};

/// Companion files on disk (or bundled, for `ENV:` and `S:`).
pub(crate) struct DiskCompanions {
    files: UadeFiles,
    module_directory: PathBuf,
}

impl DiskCompanions {
    pub(crate) fn new(files: UadeFiles, module_directory: PathBuf) -> Self {
        Self {
            files,
            module_directory,
        }
    }
}

impl DiskCompanions {
    /// Where an instrument or module-relative file lies on disk.
    fn on_disk(&self, path: CompanionPath<'_>) -> Option<PathBuf> {
        match path {
            CompanionPath::Instrument(path) => {
                find_ignoring_case(&self.module_directory.join("instruments"), path)
            }
            // Score names it from the module's path, absolute or relative
            // to the working directory.
            CompanionPath::Module(path) => {
                let exact = Path::new(path);
                if exact.is_file() {
                    Some(exact.to_path_buf())
                } else {
                    let root = if exact.has_root() { "/" } else { "." };
                    find_ignoring_case(Path::new(root), path)
                }
            }
            _ => None,
        }
    }
}

impl CompanionFiles for DiskCompanions {
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>> {
        match path {
            CompanionPath::Environment(path) => self
                .files
                .read(UadeFile::PlayerData(&format!("ENV/{path}"))),
            CompanionPath::Startup(path) => {
                self.files.read(UadeFile::PlayerData(&format!("S/{path}")))
            }
            _ => std::fs::read(self.on_disk(path)?).ok(),
        }
    }

    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        match path {
            CompanionPath::Environment(_) | CompanionPath::Startup(_) => self.load(path).is_some(),
            _ => self.on_disk(path).is_some(),
        }
    }
}
