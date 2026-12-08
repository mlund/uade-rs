// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Picks a file's eagleplayer as UADE's `uade_analyze_eagleplayer` does: by
//! content first, then by file name prefix (`AHX.tune`) or suffix
//! (`tune.ahx`), matched case-insensitively against eagleplayer.conf prefixes.

mod magic;

/// The format UADE's content check names `module`, for parsers that pick
/// by it as songinfo.c does. Where only a companion file could tell two
/// tags apart, either will do: both name the same kind of module.
pub(crate) fn content_tag(module: &[u8]) -> Option<&'static str> {
    match magic::identify(module)? {
        Magic::Format(tag) | Magic::Beside { present: tag, .. } => Some(tag),
        Magic::Packed | Magic::Rejected => None,
    }
}

use crate::{CompanionFiles, CompanionPath, Filter, Panning, SongOptions};
use magic::Magic;

/// UADE ignores name parts longer than this.
const LONGEST_PREFIX: usize = 15;

/// One line of eagleplayer.conf: a player and how to run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    name: String,
    prefixes: Vec<String>,
    settings: Vec<PlayerSetting>,
}

/// A per-player setting from eagleplayer.conf.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayerSetting {
    /// `ignore_player_check`: run even if the player rejects the module.
    IgnorePlayerCheck,
    /// `broken_song_end` (or `no_ep_end_detect`): the player's song-end
    /// report is wrong.
    BrokenSongEnd,
    /// `always_ends`: the song ends by itself; no timeout needed.
    AlwaysEnds,
    /// `never_ends`: the song loops forever.
    NeverEnds,
    /// `detect_format_by_content`: never chosen by file name.
    ContentDetectionOnly,
    /// `speed_hack`: UADE runs this player's code at one cycle per
    /// instruction; not emulated here.
    SpeedHack,
    /// `ntsc`: plays at NTSC rate; not emulated here.
    Ntsc,
    /// `epopt=...`: an option the player asks for itself.
    PlayerOption(String),
    /// `a500`, `a1200` or `no_filter`: the output filter to use.
    Filter(Filter),
    /// `panning=x`: how far to mix the sides.
    Panning(Panning),
    /// `no_panning`: hard stereo, unless `panning=` is also given.
    NoPanning,
    /// Any other word, kept as written.
    Other(String),
}

impl PlayerSetting {
    fn parse(word: &str) -> Self {
        if let Some(option) = strip_prefix_ignoring_case(word, "epopt=") {
            return Self::PlayerOption(option.to_owned());
        }
        if let Some(amount) = strip_prefix_ignoring_case(word, "panning=") {
            // As UADE: either decimal mark. A bad value means hard stereo.
            let panning = amount
                .replace(',', ".")
                .parse()
                .ok()
                .and_then(Panning::new)
                .unwrap_or(Panning::HARD_STEREO);
            return Self::Panning(panning);
        }
        match word.to_ascii_lowercase().as_str() {
            "ignore_player_check" => Self::IgnorePlayerCheck,
            "broken_song_end" | "no_ep_end_detect" => Self::BrokenSongEnd,
            "always_ends" => Self::AlwaysEnds,
            "never_ends" => Self::NeverEnds,
            "detect_format_by_content" => Self::ContentDetectionOnly,
            "speed_hack" => Self::SpeedHack,
            "ntsc" => Self::Ntsc,
            "a500" => Self::Filter(Filter::A500),
            "a1200" => Self::Filter(Filter::A1200),
            "no_filter" => Self::Filter(Filter::Off),
            "no_panning" => Self::NoPanning,
            _ => Self::Other(word.to_owned()),
        }
    }
}

impl Player {
    /// The player's file name in UADE's `players/` directory.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// File name prefixes (and suffixes) the player claims.
    #[must_use]
    pub fn prefixes(&self) -> &[String] {
        &self.prefixes
    }

    /// Settings from eagleplayer.conf.
    #[must_use]
    pub fn settings(&self) -> &[PlayerSetting] {
        &self.settings
    }

    fn has(&self, setting: &PlayerSetting) -> bool {
        self.settings.contains(setting)
    }

    /// Options to boot a song with this player: its eagleplayer.conf
    /// settings applied to the defaults.
    #[must_use]
    pub fn song_options(&self) -> SongOptions {
        SongOptions {
            ignore_player_check: self.has(&PlayerSetting::IgnorePlayerCheck),
            ignore_player_song_end: self.has(&PlayerSetting::BrokenSongEnd),
            // Last first: UADE prepends each conf word to its list.
            player_options: self
                .settings
                .iter()
                .rev()
                .filter_map(|setting| match setting {
                    PlayerSetting::PlayerOption(option) => Some(option.clone()),
                    _ => None,
                })
                .collect(),
            // UADE's filter words are flags, applied in a fixed order:
            // no_filter beats a1200, which beats a500.
            filter: [Filter::Off, Filter::A1200, Filter::A500]
                .into_iter()
                .find(|filter| self.has(&PlayerSetting::Filter(*filter)))
                .unwrap_or_default(),
            // `panning=` is applied after the flags, and its values last
            // first, so the first one wins over everything.
            panning: self
                .settings
                .iter()
                .find_map(|setting| match setting {
                    PlayerSetting::Panning(panning) => Some(*panning),
                    _ => None,
                })
                .unwrap_or(if self.has(&PlayerSetting::NoPanning) {
                    Panning::HARD_STEREO
                } else {
                    Panning::default()
                }),
            ..SongOptions::default()
        }
    }
}

/// How a player was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedBy {
    /// The file's bytes.
    Content,
    /// The file name's prefix or suffix.
    FileName,
}

/// The player for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detection<'a> {
    /// The player to boot.
    pub player: &'a Player,
    /// What decided it.
    pub by: DetectedBy,
}

/// Why no player was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotDetected {
    /// The file is packed (XPK SQSH); unpack it first.
    Packed,
    /// The file is not music (e.g. a WAV file).
    NotMusic,
    /// Neither content nor name matches a player.
    Unknown,
}

impl std::fmt::Display for NotDetected {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Packed => "the file is packed (XPK SQSH); unpack it first",
            Self::NotMusic => "the file is not music",
            Self::Unknown => "no player recognises the file",
        })
    }
}

impl std::error::Error for NotDetected {}

fn strip_prefix_ignoring_case<'a>(word: &'a str, prefix: &str) -> Option<&'a str> {
    let head = word.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| word.get(prefix.len()..))
        .flatten()
}

/// The players eagleplayer.conf lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerCatalog {
    players: Vec<Player>,
}

impl PlayerCatalog {
    /// Read eagleplayer.conf: one player per line, its name then
    /// whitespace-separated settings; `prefixes=a,b` lists its prefixes,
    /// `comment:` ends the line and `#` starts a comment line. Unknown
    /// settings are kept as [`PlayerSetting::Other`], as UADE only warns.
    #[must_use]
    pub fn parse(conf: &str) -> Self {
        let players = conf
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let name = words.next()?.to_owned();
                let mut prefixes = Vec::new();
                let mut settings = Vec::new();
                for word in words {
                    if let Some(listed) = strip_prefix_ignoring_case(word, "prefixes=") {
                        let listed = listed.split(',').filter(|prefix| !prefix.is_empty());
                        prefixes.extend(listed.map(str::to_owned));
                    } else if strip_prefix_ignoring_case(word, "comment").is_some() {
                        // UADE compares the first seven characters only.
                        break;
                    } else {
                        settings.push(PlayerSetting::parse(word));
                    }
                }
                Some(Player {
                    name,
                    prefixes,
                    settings,
                })
            })
            .collect();
        Self { players }
    }

    /// Every player, in file order.
    #[must_use]
    pub fn players(&self) -> &[Player] {
        &self.players
    }

    /// The player called `name` (its eagleplayer.conf name, any case).
    #[must_use]
    pub fn player(&self, name: &str) -> Option<&Player> {
        self.players
            .iter()
            .find(|player| player.name.eq_ignore_ascii_case(name))
    }

    /// The first player claiming `prefix`, any case.
    fn claiming(&self, prefix: &str) -> Option<&Player> {
        if prefix.len() > LONGEST_PREFIX {
            return None;
        }
        self.players.iter().find(|player| {
            player
                .prefixes
                .iter()
                .any(|claimed| claimed.eq_ignore_ascii_case(prefix))
        })
    }

    /// The player for `module`, whose file is `file_name` (a path with `/`
    /// or `\` separators, or just a name). Content decides first; a format the
    /// content shows but no player claims falls back to the name, as in UADE.
    ///
    /// # Errors
    ///
    /// [`NotDetected`] says why there is no player.
    pub fn detect(&self, module: &[u8], file_name: &str) -> Result<Detection<'_>, NotDetected> {
        self.detect_with_companions(module, file_name, &mut ())
    }

    /// As [`detect`](Self::detect), asking `companions` about files beside
    /// the module where UADE looks at them, as [`CompanionPath::Module`]
    /// paths: `file_name` plus a suffix. Startrekker modules ask, for the
    /// sound file that makes them AudioSculpture.
    ///
    /// # Errors
    ///
    /// [`NotDetected`] says why there is no player.
    pub fn detect_with_companions(
        &self,
        module: &[u8],
        file_name: &str,
        companions: &mut impl CompanionFiles,
    ) -> Result<Detection<'_>, NotDetected> {
        if module.is_empty() {
            return Err(NotDetected::Unknown);
        }
        let tag = match magic::identify(module) {
            Some(Magic::Rejected) => return Err(NotDetected::NotMusic),
            Some(Magic::Packed) => return Err(NotDetected::Packed),
            Some(Magic::Format(tag)) => Some(tag),
            Some(Magic::Beside {
                suffixes,
                present,
                absent,
            }) => {
                let beside = suffixes.iter().any(|suffix| {
                    companions.exists(CompanionPath::Module(&format!("{file_name}{suffix}")))
                });
                Some(if beside { present } else { absent })
            }
            None => None,
        };
        if let Some(player) = tag.and_then(|tag| self.claiming(tag)) {
            return Ok(Detection {
                player,
                by: DetectedBy::Content,
            });
        }
        let base_name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
        let (prefix, _) = base_name.split_once('.').ok_or(NotDetected::Unknown)?;
        let (_, suffix) = base_name.rsplit_once('.').ok_or(NotDetected::Unknown)?;
        let player = self
            .claiming(prefix)
            .or_else(|| self.claiming(suffix))
            .filter(|player| !player.has(&PlayerSetting::ContentDetectionOnly))
            .ok_or(NotDetected::Unknown)?;
        Ok(Detection {
            player,
            by: DetectedBy::FileName,
        })
    }
}
