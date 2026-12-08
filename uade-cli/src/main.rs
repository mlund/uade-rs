// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! `uade-rs`: play Amiga music with UADE's eagleplayers, emulated by
//! `uade-core`.

mod boot;
mod companions;
mod files;
#[cfg(feature = "playback")]
mod play;
#[cfg(feature = "playback")]
mod resample;
mod wav;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use uade_core::{Filter, Machine, ModuleInfo, Panning, PlayerCatalog, Status, StereoFrame};

use crate::boot::{Request, boot, player_catalog};
use crate::companions::{DiskCompanions, amiga_path};
use crate::files::UadeFiles;

#[derive(Parser)]
#[command(
    name = "uade-rs",
    version,
    about = "Play Amiga music with UADE's players"
)]
struct Cli {
    /// A UADE installation or checkout to use instead of the bundled
    /// players (default: $UADE_DIR).
    #[arg(long, global = true, value_name = "DIR")]
    uade_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Play a module through the sound card.
    #[cfg(feature = "playback")]
    Play {
        #[command(flatten)]
        song: SongArgs,
        /// Stop after this many seconds (default: when the song ends).
        #[arg(long, value_parser = parse_seconds)]
        seconds: Option<f64>,
    },
    /// Render a module to a 16-bit stereo WAV file.
    Render {
        #[command(flatten)]
        song: SongArgs,
        /// The WAV file to write.
        #[arg(short, long)]
        output: PathBuf,
        /// Seconds to render, fewer if the song ends first.
        #[arg(long, default_value_t = 60.0, value_parser = parse_seconds)]
        seconds: f64,
    },
    /// Show which player each module would be played with.
    Detect {
        /// Module files.
        #[arg(required = true)]
        modules: Vec<PathBuf>,
    },
    /// Show what a module says about itself: title, author, samples.
    Info {
        /// The module file.
        module: PathBuf,
    },
    /// List the players available.
    Players,
}

#[derive(Args)]
struct SongArgs {
    /// The module file.
    module: PathBuf,
    /// Use this player (an eagleplayer.conf name) instead of detecting one.
    #[arg(long)]
    player: Option<String>,
    /// The subsong to play (default: the player's).
    #[arg(long)]
    subsong: Option<u32>,
    /// The Amiga model whose output filter to copy (default: the player's
    /// setting, else a500).
    #[arg(long, value_enum)]
    filter: Option<FilterModel>,
    /// How far to mix left and right, 0 (Amiga hard stereo) to 1 (mono)
    /// or 2 (swapped) (default: the player's setting, else 0.7).
    #[arg(long, value_parser = parse_panning)]
    panning: Option<Panning>,
}

/// `--filter` values.
#[derive(Clone, Copy, ValueEnum)]
enum FilterModel {
    A500,
    A1200,
    Off,
}

impl From<FilterModel> for Filter {
    fn from(model: FilterModel) -> Self {
        match model {
            FilterModel::A500 => Self::A500,
            FilterModel::A1200 => Self::A1200,
            FilterModel::Off => Self::Off,
        }
    }
}

fn parse_panning(text: &str) -> Result<Panning, String> {
    text.parse()
        .ok()
        .and_then(Panning::new)
        .ok_or_else(|| format!("must be a number from 0 to 2: {text}"))
}

fn parse_seconds(text: &str) -> Result<f64, String> {
    let seconds: f64 = text.parse().map_err(|_| format!("not a number: {text}"))?;
    if seconds.is_finite() && seconds >= 0.0 {
        Ok(seconds)
    } else {
        Err("must be a finite number of seconds, zero or more".to_owned())
    }
}

impl SongArgs {
    fn request(&self) -> Request<'_> {
        Request {
            module: &self.module,
            player: self.player.as_deref(),
            subsong: self.subsong,
            filter: self.filter.map(Filter::from),
            panning: self.panning,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("uade-rs: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let files = UadeFiles::locate(cli.uade_dir.as_deref())?;
    match cli.command {
        #[cfg(feature = "playback")]
        Command::Play { song, seconds } => {
            let booted = boot(&files, &song.request())?;
            eprintln!("{}: {}", song.module.display(), booted.player);
            play::play(booted.song, seconds)
        }
        Command::Render {
            song,
            output,
            seconds,
        } => render(&files, &song, &output, seconds),
        Command::Detect { modules } => detect(&files, &modules),
        Command::Info { module } => info(&files, &module),
        Command::Players => {
            for name in files.player_names() {
                println!("{name}");
            }
            Ok(())
        }
    }
}

fn render(
    files: &UadeFiles,
    song: &SongArgs,
    output: &std::path::Path,
    seconds: f64,
) -> Result<(), String> {
    let mut booted = boot(files, &song.request())?;
    eprintln!("{}: {}", song.module.display(), booted.player);
    let failed = |error: std::io::Error| format!("{}: {error}", output.display());
    let file = std::fs::File::create(output).map_err(failed)?;
    let rate = Machine::FRAMES_PER_SECOND.round() as u32;
    let mut wav = wav::Writer::new(std::io::BufWriter::new(file), rate).map_err(failed)?;
    // Renders a second at a time, so the WAV streams out instead of buffering the song.
    let second = Machine::FRAMES_PER_SECOND.ceil() as usize;
    let mut left = (seconds * Machine::FRAMES_PER_SECOND) as usize;
    let mut piece = vec![StereoFrame::default(); second];
    while left > 0 {
        let frames = piece.get_mut(..second.min(left)).unwrap_or_default();
        left -= frames.len();
        let rendered = booted.song.render(frames);
        wav.push(frames.get(..rendered.played).unwrap_or_default())
            .map_err(failed)?;
        if let Status::Ended(_) = rendered.status {
            break;
        }
    }
    wav.finish().map_err(failed)
}

fn detect(files: &UadeFiles, modules: &[PathBuf]) -> Result<(), String> {
    let catalog = player_catalog(files)?;
    let mut all_found = true;
    for path in modules {
        let found = std::fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|module| player_for(&catalog, files, path, &module));
        match found {
            Ok(player) => println!("{}: {player}", path.display()),
            Err(why) => {
                all_found = false;
                println!("{}: {why}", path.display());
            }
        }
    }
    if all_found {
        Ok(())
    } else {
        Err("some modules have no player".to_owned())
    }
}

/// The player detection picks for `module`, read from `path`.
fn player_for(
    catalog: &PlayerCatalog,
    files: &UadeFiles,
    path: &Path,
    module: &[u8],
) -> Result<String, String> {
    let directory = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut companions = DiskCompanions::new(files.clone(), directory);
    catalog
        .detect_with_companions(module, &amiga_path(path), &mut companions)
        .map(|detection| detection.player.name().to_owned())
        .map_err(|why| why.to_string())
}

fn info(files: &UadeFiles, path: &Path) -> Result<(), String> {
    let module = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    // The module's own text needs no players, so a missing catalog only
    // costs the player line.
    let player = player_catalog(files)
        .and_then(|catalog| player_for(&catalog, files, path, &module))
        .unwrap_or_else(|why| format!("none ({why})"));
    line("player", player);
    let info = ModuleInfo::read(&module);
    let fields = [
        ("title", &info.title),
        ("author", &info.author),
        ("version", &info.version),
        ("remarks", &info.remarks),
    ];
    for (label, value) in fields {
        if let Some(value) = value {
            line(label, value);
        }
    }
    if let Some(positions) = info.positions {
        line("positions", positions);
    }
    for (number, sample) in (1..).zip(&info.samples) {
        match sample.details {
            Some(details) => println!(
                "{number:>3} {:<30} {:>7} vol {:>2} fine {:>2} loop {} +{}",
                sample.name,
                details.length,
                details.volume,
                details.finetune,
                details.loop_start,
                details.loop_length
            ),
            None => println!("{number:>3} {}", sample.name),
        }
    }
    Ok(())
}

/// One `label: value` line of `info`, values aligned.
fn line(label: &str, value: impl std::fmt::Display) {
    println!("{:<10} {value}", format!("{label}:"));
}
