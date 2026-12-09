// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Plays an AHX module with the one player it needs, so only that player is
//! linked: `cargo run --example one_player -- song.ahx`.

use uade::players::{ABYSS_HIGHEST_EXPERIENCE as AHX, Players};
use uade::{SCORE, Song, SongFiles, StereoFrame};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: one_player <module>")?;
    let module = std::fs::read(&path)?;
    let players = Players::new(&[&AHX]);
    // The catalog carries the player's eagleplayer.conf options.
    let catalog = players.catalog();
    let options = catalog.detect(&module, &path)?.player.song_options();
    let files = SongFiles {
        score: SCORE,
        player: AHX.bytes(),
        module: Some(&module),
        name: &path,
    };
    let mut song = Song::boot(files, &options, players)?;
    let mut frames = vec![StereoFrame::default(); 44_336];
    let rendered = song.render(&mut frames);
    println!(
        "{:?}: {} frames, {:?}",
        song.info().module_name,
        rendered.played,
        rendered.status
    );
    Ok(())
}
