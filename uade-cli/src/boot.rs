// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! From a module file to a playing song: pick the player, gather score
//! and the player's files, and boot.

use std::path::Path;

use uade_core::{Filter, Panning, PlayerCatalog, Song, SongFiles};

use crate::companions::{DiskCompanions, amiga_path};
use crate::files::{UadeFile, UadeFiles};

/// What to play and how.
pub(crate) struct Request<'a> {
    pub(crate) module: &'a Path,
    /// A player name overriding detection.
    pub(crate) player: Option<&'a str>,
    pub(crate) subsong: Option<u32>,
    /// Overrides the player's filter.
    pub(crate) filter: Option<Filter>,
    /// Overrides the player's panning.
    pub(crate) panning: Option<Panning>,
}

/// A booted song and the player chosen for it.
pub(crate) struct Booted {
    pub(crate) song: Song,
    pub(crate) player: String,
}

/// eagleplayer.conf's name for modules that carry their own player.
const CUSTOM: &str = "custom";

pub(crate) fn player_catalog(files: &UadeFiles) -> Result<PlayerCatalog, String> {
    let conf = files
        .read(UadeFile::PlayerConf)
        .ok_or("eagleplayer.conf not found")?;
    Ok(PlayerCatalog::parse(&String::from_utf8_lossy(&conf)))
}

pub(crate) fn boot(files: &UadeFiles, request: &Request<'_>) -> Result<Booted, String> {
    let shown = request.module.display();
    let module = std::fs::read(request.module).map_err(|error| format!("{shown}: {error}"))?;
    let catalog = player_catalog(files)?;
    let name = amiga_path(request.module);
    let module_directory = request
        .module
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut companions = DiskCompanions::new(files.clone(), module_directory);
    let (player_name, mut options) = match request.player {
        // A player eagleplayer.conf does not list still plays, with defaults.
        Some(chosen) => match catalog.player(chosen) {
            Some(player) => (player.name().to_owned(), player.song_options()),
            None => (chosen.to_owned(), uade_core::SongOptions::default()),
        },
        None => {
            let detection = catalog
                .detect_with_companions(&module, &name, &mut companions)
                .map_err(|why| format!("{shown}: {why}"))?;
            (
                detection.player.name().to_owned(),
                detection.player.song_options(),
            )
        }
    };
    options.subsong = request.subsong;
    options.filter = request.filter.unwrap_or(options.filter);
    options.panning = request.panning.unwrap_or(options.panning);
    let score = files
        .read(UadeFile::Score)
        .ok_or("UADE's score not found")?;
    // A custom module is a player of its own, with no module (uadestate.c).
    let custom = player_name == CUSTOM;
    let player = if custom {
        module.clone()
    } else {
        files
            .read(UadeFile::Player(&player_name))
            .ok_or_else(|| format!("player {player_name} not found"))?
    };
    let song = Song::boot(
        SongFiles {
            score: &score,
            player: &player,
            module: (!custom).then_some(module.as_slice()),
            name: &name,
        },
        &options,
        companions,
    )
    .map_err(|error| format!("{shown}: {player_name}: {error}"))?;
    Ok(Booted {
        song,
        player: player_name,
    })
}
