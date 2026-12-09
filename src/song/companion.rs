// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Where a file a player asks for lives, by UADE's rules for Amiga paths
//! (`uade_find_amiga_file`, unixsupport.c). Kept here so every host
//! resolves them the same way, including the refusal to leave a volume.

/// A file a player asks for besides its module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompanionPath<'a> {
    /// `ENV:` data: under UADE's `players/ENV/`, e.g. `EaglePlayer/ahx`.
    Environment(&'a str),
    /// `S:` data: under UADE's `players/S/`.
    Startup(&'a str),
    /// `Instruments:`: in the `instruments` directory beside the module.
    Instrument(&'a str),
    /// A path built from the module's name as [`SongFiles::name`] gave it,
    /// e.g. `songs/smp.tune` for the module `songs/mdat.tune`.
    ///
    /// [`SongFiles::name`]: crate::SongFiles::name
    Module(&'a str),
}

impl<'a> CompanionPath<'a> {
    /// Where `amiga_path` points; `None` for a volume UADE does not know,
    /// or a volume path climbing out with `..`.
    #[must_use]
    pub(crate) fn parse(amiga_path: &'a str) -> Option<Self> {
        let Some((volume, rest)) = amiga_path.split_once(':') else {
            return Some(Self::Module(amiga_path));
        };
        // A drive letter (`C:\mods`) starts a host path, not a volume.
        let drive = volume.len() == 1
            && volume.bytes().all(|letter| letter.is_ascii_alphabetic())
            && rest.starts_with(['\\', '/']);
        if drive {
            return Some(Self::Module(amiga_path));
        }
        if rest.split(['/', '\\']).any(|part| part == "..") {
            return None;
        }
        if volume.eq_ignore_ascii_case("ENV") {
            Some(Self::Environment(rest))
        } else if volume.eq_ignore_ascii_case("S") {
            Some(Self::Startup(rest))
        } else if volume.eq_ignore_ascii_case("Instruments") {
            Some(Self::Instrument(rest))
        } else {
            None
        }
    }
}

impl std::fmt::Display for CompanionPath<'_> {
    /// The path in Amiga form, volume names spelt as UADE spells them.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Environment(path) => write!(f, "ENV:{path}"),
            Self::Startup(path) => write!(f, "S:{path}"),
            Self::Instrument(path) => write!(f, "Instruments:{path}"),
            Self::Module(path) => f.write_str(path),
        }
    }
}

#[cfg(test)]
mod tests;
