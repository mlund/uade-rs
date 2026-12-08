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

impl CompanionFiles for DiskCompanions {
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>> {
        let found = match path {
            CompanionPath::Environment(path) => {
                return self
                    .files
                    .read(UadeFile::PlayerData(&format!("ENV/{path}")));
            }
            CompanionPath::Startup(path) => {
                return self.files.read(UadeFile::PlayerData(&format!("S/{path}")));
            }
            CompanionPath::Instrument(path) => {
                find_ignoring_case(&self.module_directory.join("instruments"), path)?
            }
            // Score names it from the module's path, absolute or relative
            // to the working directory.
            CompanionPath::Module(path) => {
                let exact = Path::new(path);
                if exact.is_file() {
                    exact.to_path_buf()
                } else {
                    let root = if exact.has_root() { "/" } else { "." };
                    find_ignoring_case(Path::new(root), path)?
                }
            }
            _ => return None,
        };
        std::fs::read(found).ok()
    }
}
