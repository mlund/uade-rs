// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! A terminal browser for a collection: filter the index, open an archive,
//! play a file from it. [`Browser`] turns keys into [`Action`]s and is
//! tested without a terminal; [`run`] draws it and carries the actions out.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{List, ListState, Paragraph};

use crate::boot::{Request, boot};
use crate::collection::{Entry, Fetcher};
use crate::files::UadeFiles;
use crate::play::{Playback, start};

/// Rows moved by Page Up and Page Down.
const PAGE: isize = 20;
/// How often the screen refreshes without a key, to notice a song ending.
const TICK: Duration = Duration::from_millis(250);
const HELP: &str = "/ filter · enter open/play · esc back · s stop · q quit";

/// What a key asks [`run`] to do beyond changing the view.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Nothing,
    Quit,
    Stop,
    /// Fetch this archive, then [`Browser::open`] it.
    Open(Entry),
    Play(PathBuf),
}

struct Row {
    entry: Entry,
    label: String,
    /// Path and label lowercased once, for filtering.
    key: String,
}

/// The archive opened, and its files.
struct Opened {
    row: usize,
    files: Vec<PathBuf>,
    /// `files` as shown: relative to the archive.
    names: Vec<String>,
    selected: usize,
}

/// What the browser shows. Selections always index into their list, or
/// are 0 when it is empty.
pub(crate) struct Browser {
    rows: Vec<Row>,
    filter: String,
    typing: bool,
    /// Indexes into `rows` of those matching `filter`.
    shown: Vec<usize>,
    selected: usize,
    opened: Option<Opened>,
}

impl Browser {
    pub(crate) fn new(entries: Vec<Entry>, label: impl Fn(&Entry) -> String) -> Self {
        let rows: Vec<Row> = entries
            .into_iter()
            .map(|entry| {
                let label = label(&entry);
                let key = format!("{}\n{label}", entry.path).to_lowercase();
                Row { entry, label, key }
            })
            .collect();
        let shown = (0..rows.len()).collect();
        Self {
            rows,
            filter: String::new(),
            typing: false,
            shown,
            selected: 0,
            opened: None,
        }
    }

    /// Updates the view for `key`, and says what else to do.
    pub(crate) fn press(&mut self, key: KeyCode) -> Action {
        if self.typing {
            match key {
                KeyCode::Enter => self.typing = false,
                KeyCode::Esc => {
                    self.typing = false;
                    self.set_filter(String::new());
                }
                KeyCode::Backspace => {
                    let mut filter = self.filter.clone();
                    filter.pop();
                    self.set_filter(filter);
                }
                KeyCode::Char(character) => {
                    let filter = format!("{}{character}", self.filter);
                    self.set_filter(filter);
                }
                _ => {}
            }
            return Action::Nothing;
        }
        match key {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('s') => return Action::Stop,
            KeyCode::Char('/') if self.opened.is_none() => self.typing = true,
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-PAGE),
            KeyCode::PageDown => self.move_by(PAGE),
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Left => self.opened = None,
            KeyCode::Enter | KeyCode::Right => {
                if let Some(file) = self.selected_file() {
                    return Action::Play(file.to_path_buf());
                }
                if let Some(entry) = self.selected_entry() {
                    return Action::Open(entry.clone());
                }
            }
            _ => {}
        }
        Action::Nothing
    }

    /// Shows `files`, `entry`'s contents in `base`. Fetching takes a while,
    /// so `entry` need no longer be the one selected.
    pub(crate) fn open(&mut self, entry: &Entry, base: &Path, files: Vec<PathBuf>) {
        if let Some(row) = self.rows.iter().position(|row| row.entry == *entry) {
            let names = files
                .iter()
                .map(|file| {
                    file.strip_prefix(base)
                        .unwrap_or(file)
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            self.opened = Some(Opened {
                row,
                files,
                names,
                selected: 0,
            });
        }
    }

    /// The rows to draw and which is selected.
    pub(crate) fn rows(&self) -> (Vec<&str>, usize) {
        match &self.opened {
            Some(opened) => (
                opened.names.iter().map(String::as_str).collect(),
                opened.selected,
            ),
            None => (
                self.shown
                    .iter()
                    .filter_map(|&index| self.rows.get(index))
                    .map(|row| row.label.as_str())
                    .collect(),
                self.selected,
            ),
        }
    }

    /// A one-line heading for what is showing.
    pub(crate) fn heading(&self) -> String {
        if self.typing {
            return format!("/{}▏", self.filter);
        }
        match &self.opened {
            Some(opened) => self
                .rows
                .get(opened.row)
                .map(|row| row.label.clone())
                .unwrap_or_default(),
            None if self.filter.is_empty() => format!("{} archives", self.rows.len()),
            None => format!(
                "{} of {} archives · /{}",
                self.shown.len(),
                self.rows.len(),
                self.filter
            ),
        }
    }

    /// Shows only entries whose path or label holds `filter`, in any case.
    fn set_filter(&mut self, filter: String) {
        let wanted = filter.to_lowercase();
        self.shown = (self.rows.iter().enumerate())
            .filter(|(_, row)| row.key.contains(&wanted))
            .map(|(index, _)| index)
            .collect();
        self.filter = filter;
        self.selected = 0;
    }

    /// Moves the selection in whichever list is showing, stopping at the ends.
    fn move_by(&mut self, rows: isize) {
        let (selected, length) = match &mut self.opened {
            Some(opened) => (&mut opened.selected, opened.files.len()),
            None => (&mut self.selected, self.shown.len()),
        };
        *selected = selected
            .saturating_add_signed(rows)
            .min(length.saturating_sub(1));
    }

    /// The selected archive, while the archive list shows.
    fn selected_entry(&self) -> Option<&Entry> {
        if self.opened.is_some() {
            return None;
        }
        let &index = self.shown.get(self.selected)?;
        self.rows.get(index).map(|row| &row.entry)
    }

    /// The selected file, while an archive is open.
    fn selected_file(&self) -> Option<&Path> {
        let opened = self.opened.as_ref()?;
        opened.files.get(opened.selected).map(PathBuf::as_path)
    }
}

/// Puts the terminal back however the browser ends.
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = ratatui::try_restore();
    }
}

fn terminal(error: impl Display) -> String {
    format!("terminal: {error}")
}

/// Browses until the user quits, opening archives through `fetcher` and
/// playing with `files`' players. Keys keep working while it fetches.
///
/// # Errors
/// When the terminal fails; fetch and playback failures only show.
pub(crate) fn run(
    mut browser: Browser,
    mut fetcher: Fetcher,
    files: &UadeFiles,
) -> Result<(), String> {
    let mut screen = ratatui::try_init().map_err(terminal)?;
    let _restore = Restore;
    let mut status = HELP.to_owned();
    let mut playback: Option<Playback> = None;
    let mut list = ListState::default();
    loop {
        if playback.as_ref().is_some_and(Playback::is_finished) {
            playback = None;
            status = "ended".to_owned();
        }
        if let Some((entry, result)) = fetcher.poll() {
            status = match result {
                Ok(unpacked) => {
                    browser.open(&entry, &unpacked.directory, unpacked.files);
                    HELP.to_owned()
                }
                Err(error) => format!("{}: {error}", entry.path),
            };
        }
        draw(&mut screen, &browser, &status, &mut list)?;
        if !event::poll(TICK).map_err(terminal)? {
            continue;
        }
        let Event::Key(key) = event::read().map_err(terminal)? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match browser.press(key.code) {
            Action::Nothing => {}
            Action::Quit => return Ok(()),
            Action::Stop => {
                playback = None;
                status = "stopped".to_owned();
            }
            Action::Open(entry) => {
                status = format!("fetching {}…", entry.path);
                if let Err(error) = fetcher.request(entry) {
                    status = error.to_string();
                }
            }
            Action::Play(file) => {
                // The old song stops before the new one boots.
                drop(playback.take());
                status = match play(files, &file) {
                    Ok((started, player)) => {
                        playback = Some(started);
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        format!("playing {name} with {player}")
                    }
                    Err(error) => error,
                };
            }
        }
    }
}

/// Boots and starts `file`; the player playing it.
fn play(files: &UadeFiles, file: &Path) -> Result<(Playback, String), String> {
    let request = Request {
        module: file,
        player: None,
        subsong: None,
        filter: None,
        panning: None,
    };
    let booted = boot(files, &request)?;
    Ok((start(booted.song, None)?, booted.player))
}

fn draw(
    screen: &mut DefaultTerminal,
    browser: &Browser,
    status: &str,
    list: &mut ListState,
) -> Result<(), String> {
    let (rows, selected) = browser.rows();
    list.select((!rows.is_empty()).then_some(selected));
    let heading = browser.heading();
    screen
        .draw(|frame| {
            let [top, middle, bottom] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            frame.render_widget(
                Paragraph::new(heading).style(Style::new().add_modifier(Modifier::BOLD)),
                top,
            );
            frame.render_stateful_widget(
                List::new(rows).highlight_style(Style::new().add_modifier(Modifier::REVERSED)),
                middle,
                list,
            );
            frame.render_widget(Paragraph::new(status), bottom);
        })
        .map(|_| ())
        .map_err(terminal)
}

#[cfg(test)]
mod tests;
