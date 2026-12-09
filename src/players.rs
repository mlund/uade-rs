// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! UADE's eagleplayers for [`Song`](crate::Song), built in, one `static` per player.
//! A host that names only the players it needs, in [`Players::new`], links
//! only those; [`Players::all`] links every one.
//!
//! The players have many authors and mixed licences: see COPYING.uade.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use uade::{SCORE, Song, SongFiles};
//! use uade::players::{ABYSS_HIGHEST_EXPERIENCE as AHX, Players};
//!
//! let module = std::fs::read("AHX.Cruisin")?;
//! let players = Players::new(&[&AHX]);
//! // The catalog carries the player's eagleplayer.conf options.
//! let catalog = players.catalog();
//! let detection = catalog.detect(&module, "AHX.Cruisin")?;
//! let player = players.get(detection.player.name()).ok_or("no such player")?;
//! let files = SongFiles {
//!     score: SCORE,
//!     player: player.bytes(),
//!     module: Some(&module),
//!     name: "AHX.Cruisin",
//! };
//! let song = Song::boot(files, &detection.player.song_options(), players.clone())?;
//! # Ok(())
//! # }
//! ```

use std::borrow::Cow;

use crate::{CompanionFiles, CompanionPath, PlayerCatalog};

include!(concat!(env!("OUT_DIR"), "/players.rs"));

/// One of UADE's eagleplayers with what it needs besides itself.
#[derive(Debug)]
pub struct BundledPlayer {
    name: &'static str,
    bytes: &'static [u8],
    /// Its eagleplayer.conf lines, with their place in the file.
    conf: &'static [(usize, &'static str)],
    /// The `ENV:` files it reads, by path below `players/`.
    companions: &'static [(&'static str, &'static [u8])],
}

impl BundledPlayer {
    /// Its eagleplayer.conf name, as [`crate::Player::name`] gives it.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The player itself, for [`crate::SongFiles::player`].
    #[must_use]
    pub fn bytes(&self) -> &'static [u8] {
        self.bytes
    }
}

/// A set of players: what a host boots songs with. It gives the catalog to
/// detect with, the players' bytes, and the `ENV:` and `S:` files they read,
/// all for the same players, so they cannot disagree.
#[derive(Debug, Clone)]
pub struct Players {
    players: Cow<'static, [&'static BundledPlayer]>,
}

impl Players {
    /// Just these players; only they are linked.
    #[must_use]
    pub fn new(players: &[&'static BundledPlayer]) -> Self {
        Self {
            players: Cow::Owned(players.to_vec()),
        }
    }

    /// Every player.
    #[must_use]
    pub fn all() -> Self {
        Self {
            players: Cow::Borrowed(ALL),
        }
    }

    /// The players, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = &'static BundledPlayer> + '_ {
        self.players.iter().copied()
    }

    /// A player by its eagleplayer.conf name, in any case as
    /// [`PlayerCatalog::player`] matches it.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'static BundledPlayer> {
        self.iter()
            .find(|player| player.name.eq_ignore_ascii_case(name))
    }

    /// The catalog of these players, in eagleplayer.conf's order, plus
    /// `custom` for modules that carry their own player.
    #[must_use]
    pub fn catalog(&self) -> PlayerCatalog {
        let mut lines: Vec<(usize, &str)> = self
            .iter()
            .flat_map(|player| player.conf.iter().copied())
            .chain(CUSTOM_CONF.iter().copied())
            .collect();
        lines.sort_unstable();
        // A player named twice gives its lines once.
        lines.dedup();
        let conf: Vec<&str> = lines.into_iter().map(|(_, line)| line).collect();
        PlayerCatalog::parse(&conf.join("\n"))
    }

    /// The players' `ENV:` and `S:` file, plus data files no player is known
    /// to read. Files beside the module are the host's to serve.
    fn companion(&self, path: CompanionPath<'_>) -> Option<&'static [u8]> {
        let key = match path {
            CompanionPath::Environment(path) => format!("ENV/{path}"),
            CompanionPath::Startup(path) => format!("S/{path}"),
            _ => return None,
        };
        // AmigaOS ignores case.
        self.iter()
            .flat_map(|player| player.companions.iter())
            .chain(SHARED_COMPANIONS.iter())
            .find(|(name, _)| name.eq_ignore_ascii_case(&key))
            .map(|(_, bytes)| *bytes)
    }
}

/// The players' `ENV:` and `S:` files, for [`crate::Song::boot`].
impl CompanionFiles for Players {
    fn load(&mut self, path: CompanionPath<'_>) -> Option<Vec<u8>> {
        self.companion(path).map(<[u8]>::to_vec)
    }

    fn exists(&mut self, path: CompanionPath<'_>) -> bool {
        self.companion(path).is_some()
    }
}
