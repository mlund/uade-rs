// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Single keys from the terminal while `play` runs, without Enter.

use std::io::{self, IsTerminal};
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

use crate::jukebox::Step;

/// What a key asks of the player.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Quit,
    Subsong(Step),
}

/// The terminal in raw mode, back to normal when dropped.
pub(crate) struct Keys(());

impl Keys {
    /// `None` when stdin isn't a terminal this process may read: scripts
    /// and pipes keep their input, and a background job plays on.
    ///
    /// # Errors
    /// When the terminal refuses raw mode.
    pub(crate) fn open() -> io::Result<Option<Self>> {
        if !io::stdin().is_terminal() || !in_foreground() {
            return Ok(None);
        }
        terminal::enable_raw_mode()?;
        Ok(Some(Self(())))
    }

    /// The next key pressed within `wait`, if it means anything.
    ///
    /// # Errors
    /// When reading the terminal fails.
    pub(crate) fn next(&self, wait: Duration) -> io::Result<Option<Key>> {
        if !event::poll(wait)? {
            return Ok(None);
        }
        Ok(match event::read()? {
            Event::Key(key) => meaning(key),
            _ => None,
        })
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // Nothing to do if this fails; the shell's `reset` recovers.
        let _ = terminal::disable_raw_mode();
    }
}

/// Whether this process owns the terminal; touching it otherwise stops us.
#[cfg(unix)]
fn in_foreground() -> bool {
    rustix::termios::tcgetpgrp(io::stdin()).is_ok_and(|group| group == rustix::process::getpgrp())
}

#[cfg(not(unix))]
fn in_foreground() -> bool {
    true
}

/// Raw mode turns Ctrl-C into a key, so it quits here.
fn meaning(key: KeyEvent) -> Option<Key> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Key::Quit),
        KeyCode::Char('q') | KeyCode::Esc => Some(Key::Quit),
        KeyCode::Char(key) => Step::from_key(key).map(Key::Subsong),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Option<Key> {
        meaning(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn keys_mean_quit_or_a_subsong() {
        let none = KeyModifiers::NONE;
        assert_eq!(press(KeyCode::Char('q'), none), Some(Key::Quit));
        assert_eq!(press(KeyCode::Esc, none), Some(Key::Quit));
        assert_eq!(
            press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(Key::Quit)
        );
        assert_eq!(press(KeyCode::Char('c'), none), None);
        assert_eq!(
            press(KeyCode::Char('+'), none),
            Some(Key::Subsong(Step::Next))
        );
        assert_eq!(
            press(KeyCode::Char('3'), none),
            Some(Key::Subsong(Step::To(3)))
        );
        assert_eq!(press(KeyCode::Enter, none), None);
    }

    #[test]
    fn releases_mean_nothing() {
        let mut key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        key.kind = KeyEventKind::Release;
        assert_eq!(meaning(key), None);
    }
}
