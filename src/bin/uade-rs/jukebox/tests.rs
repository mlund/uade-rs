// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use proptest::prelude::*;

use super::*;

/// What the fake deck and its songs share with the test.
#[derive(Clone, Default)]
struct Shared {
    live: Rc<Cell<bool>>,
    finish: Rc<RefCell<Option<Finish>>>,
    starts: Rc<RefCell<Vec<Option<u32>>>>,
}

impl Shared {
    fn end(&self) {
        *self.finish.borrow_mut() = Some(Finish::Ended);
    }

    fn fail(&self) {
        *self.finish.borrow_mut() = Some(Finish::Failed("unplugged".to_owned()));
    }

    fn starts(&self) -> Vec<Option<u32>> {
        self.starts.borrow().clone()
    }
}

/// Plays files with subsongs `range`, or none; refuses all when `fails`.
struct Fake {
    range: Option<(u32, u32)>,
    fails: bool,
    shared: Shared,
}

struct Song(Shared);

impl Finishes for Song {
    fn finish(&self) -> Option<Finish> {
        self.0.finish.borrow().clone()
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        self.0.live.set(false);
    }
}

impl Deck for Fake {
    type Playing = Song;

    fn start(&mut self, _: &Path, subsong: Option<u32>) -> Result<Started<Song>, String> {
        // Invariant: at most one song is live.
        assert!(!self.shared.live.get(), "started over a live song");
        self.shared.starts.borrow_mut().push(subsong);
        if self.fails {
            return Err("no player".to_owned());
        }
        self.shared.live.set(true);
        *self.shared.finish.borrow_mut() = None;
        Ok(Started {
            playing: Song(self.shared.clone()),
            player: "Fake".to_owned(),
            subsongs: self.range.map(|(first, last)| SubsongRange {
                first,
                last,
                current: subsong.unwrap_or(first),
            }),
        })
    }
}

fn deck(range: Option<(u32, u32)>, fails: bool) -> (Jukebox<Fake>, Shared) {
    let shared = Shared::default();
    let deck = Fake {
        range,
        fails,
        shared: shared.clone(),
    };
    (Jukebox::new(deck), shared)
}

fn jukebox(range: Option<(u32, u32)>) -> (Jukebox<Fake>, Shared) {
    deck(range, false)
}

fn file() -> PathBuf {
    PathBuf::from("dir/cm.ingame")
}

#[test]
fn plays_the_default_subsong_first() {
    let (mut jukebox, shared) = jukebox(Some((1, 3)));
    assert_eq!(jukebox.play(file(), None), Change::Started);
    assert_eq!(shared.starts(), [None]);
    assert_eq!(
        jukebox.describe().as_deref(),
        Some("cm.ingame with Fake · subsong 1 (1–3)")
    );
    assert_eq!(jukebox.poll(), None);
}

// Invariant: a step never leaves first..=last.
#[test]
fn steps_stay_within_the_range() {
    let (mut jukebox, shared) = jukebox(Some((1, 2)));
    jukebox.play(file(), None);
    assert_eq!(jukebox.step(Step::Previous), None);
    assert_eq!(jukebox.step(Step::Next), Some(Change::Started));
    assert_eq!(jukebox.step(Step::Next), None);
    assert_eq!(jukebox.step(Step::Previous), Some(Change::Started));
    assert_eq!(shared.starts(), [None, Some(2), Some(1)]);
}

// Invariant: a jump outside first..=last, or to the current subsong, does
// nothing.
#[test]
fn jumps_only_within_the_range() {
    let (mut jukebox, shared) = jukebox(Some((1, 3)));
    jukebox.play(file(), None);
    assert_eq!(jukebox.step(Step::To(3)), Some(Change::Started));
    assert_eq!(jukebox.step(Step::To(0)), None);
    assert_eq!(jukebox.step(Step::To(4)), None);
    assert_eq!(jukebox.step(Step::To(3)), None);
    assert_eq!(jukebox.step(Step::To(1)), Some(Change::Started));
    assert_eq!(shared.starts(), [None, Some(3), Some(1)]);
}

// Invariant: an ended subsong starts the next, if there is one.
#[test]
fn an_ended_subsong_starts_the_next() {
    let (mut jukebox, shared) = jukebox(Some((1, 2)));
    jukebox.play(file(), None);
    shared.end();
    assert_eq!(jukebox.poll(), Some(Change::Started));
    assert_eq!(shared.starts(), [None, Some(2)]);
    assert_eq!(
        jukebox.describe().as_deref(),
        Some("cm.ingame with Fake · subsong 2 (1–2)")
    );
}

#[test]
fn the_last_subsong_ends() {
    let (mut jukebox, shared) = jukebox(Some((1, 2)));
    jukebox.play(file(), Some(2));
    shared.end();
    assert_eq!(jukebox.poll(), Some(Change::Ended));
    assert!(!shared.live.get());
    assert_eq!(jukebox.describe(), None);
    assert_eq!(jukebox.poll(), None);
}

#[test]
fn a_song_without_subsongs_ends_when_it_ends() {
    let (mut jukebox, shared) = jukebox(None);
    jukebox.play(file(), None);
    shared.end();
    assert_eq!(jukebox.poll(), Some(Change::Ended));
    assert_eq!(shared.starts(), [None]);
}

// Invariant: with nothing playing or one subsong, a step does nothing.
#[test]
fn stepping_with_nothing_or_one_subsong_does_nothing() {
    let (mut jukebox, shared) = jukebox(Some((1, 1)));
    assert_eq!(jukebox.step(Step::Next), None);
    jukebox.play(file(), None);
    assert_eq!(jukebox.step(Step::Next), None);
    assert_eq!(jukebox.step(Step::Previous), None);
    assert_eq!(shared.starts(), [None]);
    assert_eq!(jukebox.describe().as_deref(), Some("cm.ingame with Fake"));
}

#[test]
fn stop_silences_and_forgets() {
    let (mut jukebox, shared) = jukebox(Some((1, 3)));
    jukebox.play(file(), None);
    jukebox.stop();
    assert!(!shared.live.get());
    assert_eq!(jukebox.describe(), None);
    assert_eq!(jukebox.step(Step::Next), None);
    assert_eq!(jukebox.poll(), None);
    assert_eq!(shared.starts(), [None]);
}

#[test]
fn a_failed_start_leaves_nothing_playing() {
    let (mut jukebox, _) = deck(Some((1, 3)), true);
    assert_eq!(
        jukebox.play(file(), None),
        Change::Failed("no player".to_owned())
    );
    assert_eq!(jukebox.describe(), None);
    assert_eq!(jukebox.poll(), None);
}

#[test]
fn a_card_failure_stops_instead_of_advancing() {
    let (mut jukebox, shared) = jukebox(Some((1, 3)));
    jukebox.play(file(), None);
    shared.fail();
    assert_eq!(jukebox.poll(), Some(Change::Failed("unplugged".to_owned())));
    assert!(!shared.live.get());
    assert_eq!(shared.starts(), [None]);
    assert_eq!(jukebox.poll(), None);
}

#[test]
fn keys_name_steps() {
    assert_eq!(Step::from_key('+'), Some(Step::Next));
    assert_eq!(Step::from_key('-'), Some(Step::Previous));
    assert_eq!(Step::from_key('0'), Some(Step::To(0)));
    assert_eq!(Step::from_key('9'), Some(Step::To(9)));
    assert_eq!(Step::from_key('q'), None);
    assert_eq!(Step::from_key('a'), None);
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Play,
    Next,
    Previous,
    To(u32),
    End,
    Stop,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::Play),
        Just(Op::Next),
        Just(Op::Previous),
        (0u32..12).prop_map(Op::To),
        Just(Op::End),
        Just(Op::Stop),
    ]
}

proptest! {
    // Invariants: subsongs stay in range, and at most one song is live
    // (the fake asserts that on every start).
    #[test]
    fn any_sequence_keeps_subsongs_in_range_and_one_song_live(
        (first, last) in (0u32..5).prop_flat_map(|first| (Just(first), first..first + 5)),
        ops in proptest::collection::vec(op(), 0..40),
    ) {
        let (mut jukebox, shared) = jukebox(Some((first, last)));
        for op in ops {
            match op {
                Op::Play => { jukebox.play(file(), None); }
                Op::Next => { jukebox.step(Step::Next); }
                Op::Previous => { jukebox.step(Step::Previous); }
                Op::To(subsong) => { jukebox.step(Step::To(subsong)); }
                Op::End => { shared.end(); jukebox.poll(); }
                Op::Stop => jukebox.stop(),
            }
            // Something is described exactly when a song is live.
            prop_assert_eq!(jukebox.describe().is_some(), shared.live.get());
        }
        for subsong in shared.starts().into_iter().flatten() {
            prop_assert!((first..=last).contains(&subsong), "{subsong}");
        }
    }
}

// Invariant: with one subsong, a step does nothing; a digit naming it too.
#[test]
fn a_digit_on_a_single_subsong_does_nothing() {
    let (mut jukebox, shared) = jukebox(Some((1, 1)));
    jukebox.play(file(), None);
    assert_eq!(jukebox.step(Step::To(1)), None);
    assert_eq!(shared.starts(), [None]);
}

// Invariants: a failed start mid-sequence reports Failed once, leaves
// nothing live, and later polls and steps do nothing.
#[test]
fn a_failed_start_after_an_ended_subsong_stops() {
    let (mut jukebox, shared) = jukebox(Some((1, 3)));
    jukebox.play(file(), None);
    jukebox.deck.fails = true;
    shared.end();
    assert_eq!(jukebox.poll(), Some(Change::Failed("no player".to_owned())));
    assert!(!shared.live.get());
    assert_eq!(jukebox.describe(), None);
    assert_eq!(jukebox.poll(), None);
    assert_eq!(jukebox.step(Step::Next), None);
    assert_eq!(shared.starts(), [None, Some(2)]);
}

/// Plays like [`Fake`] but always reports the first subsong as current,
/// as a player that ignores the requested one would.
struct Stubborn(Fake);

impl Deck for Stubborn {
    type Playing = Song;

    fn start(&mut self, file: &Path, subsong: Option<u32>) -> Result<Started<Song>, String> {
        let mut started = self.0.start(file, subsong)?;
        started.subsongs = started.subsongs.map(|range| SubsongRange {
            current: range.first,
            ..range
        });
        Ok(started)
    }
}

// Invariant: after the last subsong nothing plays, whatever the player
// reports as current.
#[test]
fn subsongs_end_even_if_the_player_misreports_current() {
    let shared = Shared::default();
    let mut jukebox = Jukebox::new(Stubborn(Fake {
        range: Some((1, 3)),
        fails: false,
        shared: shared.clone(),
    }));
    jukebox.play(file(), None);
    let mut changes = Vec::new();
    for _ in 0..6 {
        shared.end();
        changes.extend(jukebox.poll());
    }
    assert_eq!(
        changes,
        [Change::Started, Change::Started, Change::Ended],
        "starts: {:?}",
        shared.starts()
    );
}

// Invariant: the top of u32 neither overflows nor leaves the range.
#[test]
fn steps_at_the_top_of_u32_stay_in_range() {
    let (mut jukebox, shared) = jukebox(Some((u32::MAX - 1, u32::MAX)));
    jukebox.play(file(), Some(u32::MAX));
    assert_eq!(jukebox.step(Step::Next), None);
    shared.end();
    assert_eq!(jukebox.poll(), Some(Change::Ended));
    assert_eq!(shared.starts(), [Some(u32::MAX)]);
}
