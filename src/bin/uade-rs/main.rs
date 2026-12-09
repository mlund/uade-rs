// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! `uade-rs`: play Amiga music with UADE's eagleplayers.

mod boot;
mod browse;
mod collection;
mod companions;
mod files;
mod jukebox;
mod keys;
mod lha;
mod play;
mod resample;
mod unexotica;
mod wav;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use uade::{FRAMES_PER_SECOND, Filter, ModuleInfo, Panning, PlayerCatalog, Status, StereoFrame};

use crate::boot::{Request, boot};
use crate::browse::{Browser, terminal};
use crate::collection::{Cache, Fetcher};
use crate::companions::{DiskCompanions, amiga_path};
use crate::files::UadeFiles;
use crate::jukebox::{Change, Jukebox, Speakers};
use crate::keys::{Key, Keys};
use crate::unexotica::IndexSource;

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
    Play {
        #[command(flatten)]
        song: SongArgs,
        /// Stop each subsong after this many seconds (default: when it ends).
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
    /// Browse UnExoticA's game and demo music, fetched as you play it.
    #[command(args_conflicts_with_subcommands = true)]
    Unexotica {
        #[command(subcommand)]
        command: Option<Unexotica>,
        #[command(flatten)]
        browse: BrowseArgs,
    },
}

#[derive(Subcommand)]
enum Unexotica {
    /// Crawl the FTP server for every archive and save the list (minutes).
    Index {
        /// Where to save it (default: the config directory, where browse looks).
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = unexotica::HOST)]
        host: String,
    },
    /// Pick an archive from the saved list, then a file in it to play
    /// (the default).
    Browse(BrowseArgs),
}

#[derive(Args)]
struct BrowseArgs {
    /// The list to read (default: the one index saved, else the bundled one).
    #[arg(long)]
    index: Option<PathBuf>,
    /// Where fetched archives are unpacked (default: a temporary directory).
    #[arg(long, value_name = "DIR")]
    cache_dir: Option<PathBuf>,
    #[arg(long, default_value = unexotica::HOST)]
    host: String,
}

#[derive(Args)]
struct SongArgs {
    /// The module file.
    module: PathBuf,
    /// Use this player (an eagleplayer.conf name) instead of detecting one.
    #[arg(long)]
    player: Option<String>,
    /// The subsong to play; `play` goes on through the later ones
    /// (default: the player's).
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
        Command::Play { song, seconds } => play(&files, &song, seconds),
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
        Command::Unexotica {
            command,
            browse: defaults,
        } => match command {
            Some(Unexotica::Index { output, host }) => index(output, &host),
            Some(Unexotica::Browse(args)) => browse(args, &files),
            None => browse(defaults, &files),
        },
    }
}

/// How often `play` checks whether a subsong has finished.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

const NO_HOME: &str = "no config directory: give the index's path";

/// Crawls `host` and saves the index, replacing any old one only once the
/// new one is complete.
fn index(output: Option<PathBuf>, host: &str) -> Result<(), String> {
    let path = output
        .or_else(|| collection::config_file(unexotica::INDEX))
        .ok_or(NO_HOME)?;
    let mut folders = 0;
    let entries = unexotica::Ftp::new(host)
        .crawl(|folder| {
            folders += 1;
            eprint!("\r{folders} folders: {folder:<60.60}");
        })
        .map_err(|error| format!("{host}: {error}"))?;
    eprintln!(
        "\r{} archives in {folders} folders{:<60}",
        entries.len(),
        ""
    );
    let text = unexotica::format_index(&entries);
    collection::replace_atomically(&path, |staging| std::fs::write(staging, &text))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    eprintln!("saved {}", path.display());
    Ok(())
}

/// Browses the saved index of UnExoticA, fetching from its host.
fn browse(
    BrowseArgs {
        index,
        cache_dir,
        host,
    }: BrowseArgs,
    files: &UadeFiles,
) -> Result<(), String> {
    let source = IndexSource::choose(index, collection::config_file(unexotica::INDEX));
    let text = source.read().map_err(|error| {
        let hint = if error.kind() == std::io::ErrorKind::NotFound {
            "; run `uade-rs unexotica index` to save one"
        } else {
            ""
        };
        format!("{source}: {error}{hint}")
    })?;
    let entries = unexotica::parse_index(&text);
    if entries.is_empty() {
        return Err(format!("{source}: no archives listed"));
    }
    let cache = match cache_dir {
        Some(directory) => Cache::new(directory),
        None => Cache::temporary("unexotica")
            .map_err(|error| format!("cache: {error}; pass --cache-dir"))?,
    };
    let browser = Browser::new(entries, unexotica::label);
    let fetcher = Fetcher::spawn(unexotica::Ftp::new(&host), cache);
    browse::run(browser, fetcher, files)
}

/// Plays `song` from its subsong on through the last, each for at most
/// `seconds`, naming each as it starts. At a terminal, `+`/`-` and digits
/// pick the subsong and `q` quits.
fn play(files: &UadeFiles, song: &SongArgs, seconds: Option<f64>) -> Result<(), String> {
    let keys = Keys::open().map_err(terminal)?;
    // Raw mode leaves the cursor where a bare line feed puts it.
    let newline = if keys.is_some() { "\r\n" } else { "\n" };
    let deck = Speakers::like(files.clone(), &song.request(), seconds);
    let mut jukebox = Jukebox::new(deck);
    let mut change = Some(jukebox.play(song.module.clone(), song.subsong));
    loop {
        match change {
            Some(Change::Started) => {
                if let Some(now) = jukebox.describe() {
                    eprint!("{now}{newline}");
                }
            }
            Some(Change::Ended) => return Ok(()),
            Some(Change::Failed(error)) => return Err(error),
            None => {}
        }
        let key = match &keys {
            Some(keys) => keys.next(POLL_INTERVAL).map_err(terminal)?,
            None => {
                std::thread::sleep(POLL_INTERVAL);
                None
            }
        };
        change = match key {
            Some(Key::Quit) => return Ok(()),
            Some(Key::Subsong(step)) => jukebox.step(step),
            None => jukebox.poll(),
        };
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
    let rate = FRAMES_PER_SECOND.round() as u32;
    let mut wav = wav::Writer::new(std::io::BufWriter::new(file), rate).map_err(failed)?;
    // Renders a second at a time, so the WAV streams out instead of buffering the song.
    let second = FRAMES_PER_SECOND.ceil() as usize;
    let mut left = (seconds * FRAMES_PER_SECOND) as usize;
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
    let catalog = files.catalog()?;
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
    let player = files
        .catalog()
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
