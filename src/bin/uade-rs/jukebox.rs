// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Plays a file's subsongs one at a time: steps between them on request
//! and moves on when one ends. The library can't switch subsong while a
//! song plays, so each step boots the file again.

use std::path::{Path, PathBuf};

use uade::SubsongRange;

use crate::boot::{Request, boot};
use crate::files::UadeFiles;
use crate::play::{Playback, start};

/// How a song stopped playing on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Finish {
    /// It ended or its time was up, and has been heard to the end.
    Ended,
    /// The sound card failed, for this reason.
    Failed(String),
}

/// A song playing somewhere; dropping it silences it.
pub(crate) trait Finishes {
    /// `None` while it is still heard.
    fn finish(&self) -> Option<Finish>;
}

/// Starts one subsong of a file.
pub(crate) trait Deck {
    type Playing: Finishes;

    /// # Errors
    /// Why the file can't play, for the user.
    fn start(
        &mut self,
        file: &Path,
        subsong: Option<u32>,
    ) -> Result<Started<Self::Playing>, String>;
}

/// A subsong just started, with what the player reported.
pub(crate) struct Started<P> {
    pub(crate) playing: P,
    pub(crate) player: String,
    pub(crate) subsongs: Option<SubsongRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Next,
    Previous,
    /// This subsong.
    To(u32),
}

impl Step {
    /// The step a player key asks for: `+`, `-` or a subsong digit.
    pub(crate) fn from_key(key: char) -> Option<Self> {
        match key {
            '+' => Some(Self::Next),
            '-' => Some(Self::Previous),
            _ => key.to_digit(10).map(Self::To),
        }
    }

    /// The subsong this step leads to from `range.current`, if in range
    /// and not the current one.
    fn target(self, range: SubsongRange) -> Option<u32> {
        let subsong = match self {
            Self::Next => range.current.checked_add(1),
            Self::Previous => range.current.checked_sub(1),
            Self::To(subsong) => Some(subsong),
        };
        subsong.filter(|&subsong| {
            subsong != range.current && (range.first..=range.last).contains(&subsong)
        })
    }
}

/// What changed in a call; `None` from a call means nothing did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Change {
    /// A subsong started; [`Jukebox::describe`] names it.
    Started,
    /// The last subsong ended; nothing plays.
    Ended,
    /// Playing failed for this reason; nothing plays.
    Failed(String),
}

/// At most one song plays: the old one is silenced before the next boots.
pub(crate) struct Jukebox<D: Deck> {
    deck: D,
    now: Option<Now<D::Playing>>,
}

struct Now<P> {
    file: PathBuf,
    started: Started<P>,
}

impl<D: Deck> Jukebox<D> {
    pub(crate) fn new(deck: D) -> Self {
        Self { deck, now: None }
    }

    /// Starts `file` at `subsong`, or the player's default.
    pub(crate) fn play(&mut self, file: PathBuf, subsong: Option<u32>) -> Change {
        // Two emulators would play over each other for the boot's length.
        self.now = None;
        match self.deck.start(&file, subsong) {
            Ok(mut started) => {
                // Step from the subsong asked for: a player may report
                // another, and stepping from that could replay it forever.
                if let (Some(range), Some(subsong)) = (&mut started.subsongs, subsong) {
                    range.current = subsong;
                }
                self.now = Some(Now { file, started });
                Change::Started
            }
            Err(error) => Change::Failed(error),
        }
    }

    /// Plays the subsong `step` leads to; outside the range, or with
    /// nothing playing, nothing changes.
    pub(crate) fn step(&mut self, step: Step) -> Option<Change> {
        let subsong = self.subsong(step)?;
        let Now { file, .. } = self.now.take()?;
        Some(self.play(file, Some(subsong)))
    }

    pub(crate) fn stop(&mut self) {
        self.now = None;
    }

    /// Moves on to the next subsong once the current one ends.
    pub(crate) fn poll(&mut self) -> Option<Change> {
        match self.now.as_ref()?.started.playing.finish()? {
            // Every later subsong would fail the same way.
            Finish::Failed(error) => {
                self.now = None;
                Some(Change::Failed(error))
            }
            Finish::Ended => Some(self.step(Step::Next).unwrap_or_else(|| {
                self.now = None;
                Change::Ended
            })),
        }
    }

    /// What is playing: file, player and, when there are several, subsong.
    pub(crate) fn describe(&self) -> Option<String> {
        let Now { file, started } = self.now.as_ref()?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let mut text = format!("{name} with {}", started.player);
        if let Some(range) = started.subsongs.filter(|range| range.first < range.last) {
            let SubsongRange {
                first,
                last,
                current,
            } = range;
            text.push_str(&format!(" · subsong {current} ({first}–{last})"));
        }
        Some(text)
    }

    fn subsong(&self, step: Step) -> Option<u32> {
        step.target(self.now.as_ref()?.started.subsongs?)
    }
}

/// Plays through the sound card.
pub(crate) struct Speakers {
    files: UadeFiles,
    player: Option<String>,
    filter: Option<uade::Filter>,
    panning: Option<uade::Panning>,
    /// The longest each subsong plays.
    seconds: Option<f64>,
}

impl Speakers {
    pub(crate) fn new(files: UadeFiles) -> Self {
        Self {
            files,
            player: None,
            filter: None,
            panning: None,
            seconds: None,
        }
    }

    /// Plays like `request`, apart from its module and subsong.
    pub(crate) fn like(files: UadeFiles, request: &Request<'_>, seconds: Option<f64>) -> Self {
        Self {
            files,
            player: request.player.map(str::to_owned),
            filter: request.filter,
            panning: request.panning,
            seconds,
        }
    }
}

impl Deck for Speakers {
    type Playing = Playback;

    fn start(&mut self, file: &Path, subsong: Option<u32>) -> Result<Started<Playback>, String> {
        let request = Request {
            module: file,
            player: self.player.as_deref(),
            subsong,
            filter: self.filter,
            panning: self.panning,
        };
        let booted = boot(&self.files, &request)?;
        // The song moves to the renderer, so ask before starting it.
        let subsongs = booted.song.subsongs();
        Ok(Started {
            playing: start(booted.song, self.seconds)?,
            player: booted.player,
            subsongs,
        })
    }
}

#[cfg(test)]
mod tests;
