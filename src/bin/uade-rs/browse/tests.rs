// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use proptest::prelude::*;

use super::*;
use crate::collection::RelPath;

fn browser(paths: &[&str]) -> Browser {
    let entries = paths
        .iter()
        .map(|path| Entry {
            path: RelPath::new(path).unwrap(),
            size: None,
        })
        .collect();
    Browser::new(entries, crate::unexotica::label)
}

fn entry(path: &str) -> Entry {
    Entry {
        path: RelPath::new(path).unwrap(),
        size: None,
    }
}

fn selected(browser: &Browser) -> Option<&str> {
    browser.selected_entry().map(|entry| entry.path.as_str())
}

fn typed(browser: &mut Browser, text: &str) {
    browser.press(KeyCode::Char('/'));
    for character in text.chars() {
        browser.press(KeyCode::Char(character));
    }
    browser.press(KeyCode::Enter);
}

const PATHS: [&str; 3] = [
    "Game/Fulton_Douglas/Immortal.lha",
    "Game/Hulsbeck_Chris/Turrican.lha",
    "Demo/Aho_Mika/Stuff.lha",
];

#[test]
fn filter_matches_labels_and_paths_in_any_case() {
    let mut browser = browser(&PATHS);
    browser.set_filter("chris".to_owned());
    assert_eq!(selected(&browser), Some(PATHS[1]));
    // The label spells "Fulton Douglas"; the path "Fulton_Douglas".
    browser.set_filter("FULTON DOUGLAS".to_owned());
    assert_eq!(selected(&browser), Some(PATHS[0]));
    browser.set_filter("fulton_douglas".to_owned());
    assert_eq!(selected(&browser), Some(PATHS[0]));
    browser.set_filter("demo/".to_owned());
    assert_eq!(browser.rows().0, ["Demo · Aho Mika · Stuff"]);
}

#[test]
fn typing_edits_the_filter_and_keys_stay_text() {
    let mut browser = browser(&PATHS);
    // 'q' and 's' are letters while typing, not quit and stop.
    typed(&mut browser, "qs");
    assert_eq!(browser.rows().0.len(), 0);
    assert_eq!(browser.heading(), "0 of 3 archives · /qs");
    browser.press(KeyCode::Char('/'));
    browser.press(KeyCode::Backspace);
    browser.press(KeyCode::Backspace);
    assert_eq!(browser.heading(), "/▏");
    for character in "tur".chars() {
        browser.press(KeyCode::Char(character));
    }
    assert_eq!(browser.press(KeyCode::Enter), Action::Nothing);
    assert_eq!(selected(&browser), Some(PATHS[1]));
    // Esc while typing clears it.
    browser.press(KeyCode::Char('/'));
    browser.press(KeyCode::Esc);
    assert_eq!(browser.heading(), "3 archives");
}

#[test]
fn keys_give_actions() {
    let mut browser = browser(&PATHS);
    assert_eq!(browser.press(KeyCode::Char('q')), Action::Quit);
    assert_eq!(browser.press(KeyCode::Char('s')), Action::Stop);
    browser.press(KeyCode::Down);
    let Action::Open(entry) = browser.press(KeyCode::Enter) else {
        panic!("enter on an archive opens it");
    };
    assert_eq!(entry.path.as_str(), PATHS[1]);
}

#[test]
fn nothing_matching_selects_nothing() {
    let mut browser = browser(&PATHS);
    typed(&mut browser, "zzz");
    browser.press(KeyCode::PageDown);
    assert_eq!(selected(&browser), None);
    assert_eq!(browser.rows(), (vec![], 0));
    assert_eq!(browser.press(KeyCode::Enter), Action::Nothing);
    // Fetched archives open even when filtered out of sight.
    browser.open(&entry(PATHS[0]), Path::new("x"), vec![PathBuf::from("x/y")]);
    assert_eq!(browser.heading(), "Game · Fulton Douglas · Immortal");
}

#[test]
fn moving_stops_at_the_ends() {
    let mut browser = browser(&PATHS);
    browser.press(KeyCode::Up);
    assert_eq!(selected(&browser), Some(PATHS[0]));
    browser.press(KeyCode::PageDown);
    assert_eq!(selected(&browser), Some(PATHS[2]));
    browser.press(KeyCode::Char('k'));
    assert_eq!(selected(&browser), Some(PATHS[1]));
    browser.press(KeyCode::PageUp);
    browser.press(KeyCode::Char('j'));
    assert_eq!(selected(&browser), Some(PATHS[1]));
}

#[test]
fn open_lists_files_play_and_back() {
    let mut browser = browser(&PATHS);
    let base = PathBuf::from("cache").join("Turrican.lha");
    // The selection moved on while it was fetched.
    browser.press(KeyCode::Down);
    browser.press(KeyCode::Down);
    browser.open(
        &entry(PATHS[1]),
        &base,
        vec![base.join("mdat.turrican"), base.join("smp.turrican")],
    );
    assert_eq!(selected(&browser), None);
    assert_eq!(browser.heading(), "Game · Hulsbeck Chris · Turrican");
    assert_eq!(browser.rows(), (vec!["mdat.turrican", "smp.turrican"], 0));
    // No filtering inside an archive.
    browser.press(KeyCode::Char('/'));
    assert_eq!(browser.heading(), "Game · Hulsbeck Chris · Turrican");
    browser.press(KeyCode::Down);
    assert_eq!(
        browser.press(KeyCode::Enter),
        Action::Play(base.join("smp.turrican"))
    );
    browser.press(KeyCode::Esc);
    assert_eq!(browser.selected_file(), None);
    assert_eq!(selected(&browser), Some(PATHS[2]));
}

fn key() -> impl Strategy<Value = KeyCode> {
    prop_oneof![
        "[a-z/ ]".prop_map(|text| KeyCode::Char(text.chars().next().unwrap_or('a'))),
        Just(KeyCode::Up),
        Just(KeyCode::Down),
        Just(KeyCode::PageUp),
        Just(KeyCode::PageDown),
        Just(KeyCode::Enter),
        Just(KeyCode::Esc),
        Just(KeyCode::Backspace),
    ]
}

proptest! {
    // Invariant: a selection always indexes into its list, or is 0 when empty.
    #[test]
    fn selection_stays_in_its_list(
        keys in prop::collection::vec(key(), 0..40),
        files in 0_usize..4,
    ) {
        let mut browser = browser(&PATHS);
        for key in keys {
            if let Action::Open(opened) = browser.press(key) {
                browser.open(
                    &opened,
                    Path::new(""),
                    (0..files).map(|index| PathBuf::from(index.to_string())).collect(),
                );
            }
            let (rows, selected) = browser.rows();
            prop_assert!(selected < rows.len() || (rows.is_empty() && selected == 0));
            prop_assert_eq!(
                browser.selected_entry().is_some() || browser.selected_file().is_some(),
                !rows.is_empty()
            );
        }
    }
}

#[test]
fn plus_and_minus_step_subsongs() {
    let mut browser = browser(&PATHS);
    assert_eq!(
        browser.press(KeyCode::Char('+')),
        Action::Subsong(Step::Next)
    );
    assert_eq!(
        browser.press(KeyCode::Char('-')),
        Action::Subsong(Step::Previous)
    );
    assert_eq!(
        browser.press(KeyCode::Char('0')),
        Action::Subsong(Step::To(0))
    );
    assert_eq!(
        browser.press(KeyCode::Char('7')),
        Action::Subsong(Step::To(7))
    );
}

// Invariant: while typing, every character edits the filter.
#[test]
fn plus_while_typing_edits_the_filter() {
    let mut browser = browser(&PATHS);
    browser.press(KeyCode::Char('/'));
    assert_eq!(browser.press(KeyCode::Char('+')), Action::Nothing);
    assert_eq!(browser.filter, "+");
}
