// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! uade-rs in the browser: open an LHA archive or a module, list what
//! plays, and render it as Web Audio float samples. The logic is in
//! [`archive`]; this file only crosses into JavaScript.

#![deny(missing_docs)]

pub mod archive;

use wasm_bindgen::prelude::*;

use crate::archive::{Archive, Playback};

/// Output frames per second: give `AudioContext` this rate and the browser
/// does any resampling.
#[wasm_bindgen(js_name = framesPerSecond)]
#[must_use]
pub fn frames_per_second() -> f64 {
    uade::FRAMES_PER_SECOND
}

/// An opened archive, for JavaScript.
#[wasm_bindgen]
pub struct WebArchive(Archive);

#[wasm_bindgen]
impl WebArchive {
    /// Open `bytes`, an LHA archive or the single module `file_name`.
    ///
    /// # Errors
    /// The reason, when an archive does not unpack.
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: Vec<u8>, file_name: &str) -> Result<WebArchive, JsError> {
        Archive::open(bytes, file_name)
            .map(Self)
            .map_err(|error| JsError::new(&error.to_string()))
    }

    /// Every file's name, in archive order.
    #[must_use]
    pub fn files(&self) -> Vec<String> {
        self.0.files().map(str::to_owned).collect()
    }

    /// The playable files as `[path, player, byName]` triples: a flat
    /// array, each third entry `"name"` or `"content"`.
    #[must_use]
    pub fn songs(&self) -> Vec<String> {
        self.0
            .songs()
            .into_iter()
            .flat_map(|song| {
                let by = match song.by {
                    uade::DetectedBy::Content => "content",
                    uade::DetectedBy::FileName => "name",
                };
                [song.path, song.player, by.to_owned()]
            })
            .collect()
    }

    /// Boot `path` at `subsong` (or the player's default).
    ///
    /// # Errors
    /// Why the song did not start.
    pub fn play(&self, path: &str, subsong: Option<u32>) -> Result<WebPlayback, JsError> {
        self.0
            .play(path, subsong)
            .map(WebPlayback)
            .map_err(|error| JsError::new(&format!("{path}: {error}")))
    }
}

/// A playing song, for JavaScript.
#[wasm_bindgen]
pub struct WebPlayback(Playback);

#[wasm_bindgen]
impl WebPlayback {
    /// Fill `out` with interleaved stereo samples; whether it still plays.
    pub fn render(&mut self, out: &mut [f32]) -> bool {
        self.0.render(out)
    }

    /// The song's title, if the module states one.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn title(&self) -> Option<String> {
        self.0.info().module_name.clone()
    }

    /// The eagleplayer's own name.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn player(&self) -> Option<String> {
        self.0.info().player_name.clone()
    }

    /// The music format, e.g. "AHX".
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn format(&self) -> Option<String> {
        self.0.info().format_name.clone()
    }

    /// `[first, last, current]` subsong, if the player reported them.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn subsongs(&self) -> Option<Vec<u32>> {
        self.0
            .subsongs()
            .map(|range| vec![range.first, range.last, range.current])
    }
}
