// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! The `uade-rs` command, run as a user would. Most tests use a stand-in
//! UADE directory; the rest use the real players.
#![cfg(feature = "cli")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh directory under the system's temporary one.
fn scratch(name: &str) -> std::io::Result<PathBuf> {
    let directory =
        std::env::temp_dir().join(format!("uade-rs-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

/// A stand-in UADE directory: a conf naming one player, which is absent.
fn stand_in_uade(name: &str) -> std::io::Result<PathBuf> {
    let root = scratch(name)?;
    std::fs::create_dir_all(root.join("players"))?;
    std::fs::write(
        root.join("eagleplayer.conf"),
        "AbyssHighestExperience\tprefixes=ahx,thx\n",
    )?;
    std::fs::write(root.join("score"), [0x60, 0xFE])?;
    Ok(root)
}

fn uade_rs(uade_dir: &Path, arguments: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_uade-rs"))
        .arg("--uade-dir")
        .arg(uade_dir)
        .args(arguments)
        .output()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn missing_module_fails_with_a_message() -> std::io::Result<()> {
    let root = stand_in_uade("missing")?;
    let output = uade_rs(&root, &["render", "no-such.mod", "-o", "unused.wav"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no-such.mod"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(root)
}

#[test]
fn endless_render_is_refused() -> std::io::Result<()> {
    let root = stand_in_uade("endless")?;
    let output = uade_rs(
        &root,
        &["render", "x.ahx", "-o", "x.wav", "--seconds", "inf"],
    )?;
    assert!(!output.status.success());
    assert!(stderr(&output).contains("finite"), "{}", stderr(&output));
    std::fs::remove_dir_all(root)
}

#[test]
fn missing_player_fails_with_a_message() -> std::io::Result<()> {
    let root = stand_in_uade("unknown-player")?;
    let module = root.join("tune.ahx");
    std::fs::write(&module, b"THX\x01 song")?;
    let module = module.to_string_lossy().into_owned();
    let output = uade_rs(&root, &["render", &module, "-o", "unused.wav"])?;
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(
        message.contains("player AbyssHighestExperience not found"),
        "{message}"
    );
    std::fs::remove_dir_all(root)
}

#[test]
fn detect_names_each_module_and_fails_for_unknown_ones() -> std::io::Result<()> {
    let root = stand_in_uade("detect")?;
    let known = root.join("renamed.bin");
    std::fs::write(&known, b"THX\x00 song")?;
    let unknown = root.join("mystery.bin");
    std::fs::write(&unknown, [0xEE; 32])?;
    let known = known.to_string_lossy().into_owned();
    let unknown = unknown.to_string_lossy().into_owned();

    let output = uade_rs(&root, &["detect", &known, &unknown])?;
    let stdout = stdout(&output);
    assert!(
        stdout.contains(&format!("{known}: AbyssHighestExperience")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("{unknown}: no player")),
        "{stdout}"
    );
    assert!(!output.status.success());
    std::fs::remove_dir_all(root)
}

// A Startrekker module is AudioSculpture when a sound file lies beside it.
#[test]
fn detect_looks_beside_startrekker_modules() -> std::io::Result<()> {
    let root = stand_in_uade("siblings")?;
    std::fs::write(
        root.join("eagleplayer.conf"),
        "AudioSculpture\tprefixes=mod_adsc4\nStartrekker\tprefixes=mod_flt4\n",
    )?;
    let module = root.join("song.mod");
    let mut bytes = vec![0; 0x43C];
    bytes.splice(0x438.., *b"FLT4");
    std::fs::write(&module, bytes)?;
    let module = module.to_string_lossy().into_owned();

    let before = uade_rs(&root, &["detect", &module])?;
    std::fs::write(root.join("song.mod.nt"), b"")?;
    let after = uade_rs(&root, &["detect", &module])?;
    assert!(
        stdout(&before).contains(": Startrekker"),
        "{}",
        stdout(&before)
    );
    assert!(
        stdout(&after).contains(": AudioSculpture"),
        "{}",
        stdout(&after)
    );
    std::fs::remove_dir_all(root)
}

#[test]
fn players_lists_the_player_files() -> std::io::Result<()> {
    let root = stand_in_uade("players")?;
    std::fs::write(root.join("players/SomePlayer"), b"")?;
    let output = uade_rs(&root, &["players"])?;
    assert!(output.status.success());
    assert_eq!(stdout(&output), "SomePlayer\n");
    std::fs::remove_dir_all(root)
}

#[test]
fn panning_out_of_range_is_refused() -> std::io::Result<()> {
    let root = stand_in_uade("panning")?;
    let output = uade_rs(&root, &["render", "x.ahx", "-o", "x.wav", "--panning", "3"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("from 0 to 2"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(root)
}

/// The first second of the reference song, rendered with `options`.
fn render_reference(name: &str, options: &[&str]) -> std::io::Result<Vec<u8>> {
    let out = scratch(name)?.join("out.wav");
    let song = Path::new(env!("CARGO_MANIFEST_DIR")).join("songs/AHX.Cruisin");
    let output = Command::new(env!("CARGO_BIN_EXE_uade-rs"))
        .env_remove("UADE_DIR")
        .arg("render")
        .arg(&song)
        .arg("-o")
        .arg(&out)
        .args(["--seconds", "1"])
        .args(options)
        .output()?;
    assert!(output.status.success(), "{}", stderr(&output));
    let wav = std::fs::read(&out)?;
    std::fs::remove_file(out)?;
    Ok(wav)
}

// The flags reach the song: each choice sounds different.
#[test]
fn filter_and_panning_flags_change_the_sound() -> std::io::Result<()> {
    let default = render_reference("default", &[])?;
    let raw = render_reference("raw", &["--filter", "off", "--panning", "0"])?;
    let a1200 = render_reference("a1200", &["--filter", "a1200"])?;
    let explicit = render_reference("explicit", &["--filter", "a500", "--panning", "0.7"])?;
    assert_ne!(default, raw);
    assert_ne!(default, a1200);
    assert_eq!(default, explicit);
    Ok(())
}

// The command-line counterpart of UADE's smoke test: the reference song,
// detected by content and played by the bundled player from its first note.
#[test]
fn real_render_writes_the_ahx_song() -> std::io::Result<()> {
    let out = scratch("render")?.join("cruisin.wav");
    let song = Path::new(env!("CARGO_MANIFEST_DIR")).join("songs/AHX.Cruisin");
    let output = Command::new(env!("CARGO_BIN_EXE_uade-rs"))
        .env_remove("UADE_DIR")
        .arg("render")
        .arg(&song)
        .arg("-o")
        .arg(&out)
        .args(["--seconds", "2"])
        .output()?;
    assert!(output.status.success(), "{}", stderr(&output));

    let wav = std::fs::read(&out)?;
    assert_eq!(wav.get(24..28), Some(&44_336_u32.to_le_bytes()[..]));
    let frames = (wav.len() - 44) / 4;
    assert_eq!(frames, (2.0 * 3_546_895.0 / 80.0) as usize);
    // Music within the first tenth of a second: start-up is skipped.
    let first_tenth = wav.get(44..44 + 4434 * 4).unwrap_or_default();
    assert!(first_tenth.iter().any(|byte| *byte != 0));
    std::fs::remove_file(out)
}

// uadestate.c plays a module detected as `custom` as the
// player itself, with no module; there is no players/custom file to load.
#[test]
fn custom_modules_are_their_own_player() -> std::io::Result<()> {
    let directory = scratch("custom")?;
    let player = Path::new(env!("CARGO_MANIFEST_DIR")).join("players/AbyssHighestExperience");
    let module = directory.join("cust.Selfplaying");
    std::fs::copy(player, &module)?;
    let out = directory.join("custom.wav");
    let output = Command::new(env!("CARGO_BIN_EXE_uade-rs"))
        .env_remove("UADE_DIR")
        .arg("render")
        .arg(&module)
        .arg("-o")
        .arg(&out)
        .args(["--seconds", "1"])
        .output()?;
    let message = stderr(&output);
    assert!(!message.contains("player custom not found"), "{message}");
    std::fs::remove_dir_all(directory)
}

// The checkout has conf, players and score, as a UADE checkout does.
#[test]
fn this_checkout_serves_as_uade_dir() -> std::io::Result<()> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let song = repository.join("songs/AHX.Cruisin");
    let out = scratch("checkout-as-uade-dir")?.join("out.wav");
    let song = song.to_string_lossy().into_owned();
    let out_arg = out.to_string_lossy().into_owned();
    let output = uade_rs(
        repository,
        &["render", &song, "-o", &out_arg, "--seconds", "1"],
    )?;
    assert!(output.status.success(), "{}", stderr(&output));
    Ok(())
}

#[test]
fn browse_without_an_index_says_how_to_make_one() -> std::io::Result<()> {
    let root = stand_in_uade("no-index")?;
    let missing = root.join("no-such-index.txt");
    let output = uade_rs(
        &root,
        &["unexotica", "browse", "--index", &missing.to_string_lossy()],
    )?;
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains("no-such-index.txt"), "{message}");
    assert!(message.contains("unexotica index"), "{message}");
    std::fs::remove_dir_all(root)
}

#[test]
fn unexotica_alone_browses() -> std::io::Result<()> {
    let root = stand_in_uade("bare-unexotica")?;
    let missing = root.join("no-such-index.txt");
    let output = uade_rs(&root, &["unexotica", "--index", &missing.to_string_lossy()])?;
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains("no-such-index.txt"), "{message}");
    assert!(message.contains("unexotica index"), "{message}");
    std::fs::remove_dir_all(root)
}

#[test]
fn browse_refuses_an_index_without_archives() -> std::io::Result<()> {
    let root = stand_in_uade("empty-index")?;
    let index = root.join("index.txt");
    std::fs::write(&index, "# nothing\nGame/A/readme.txt\n")?;
    let output = uade_rs(
        &root,
        &["unexotica", "browse", "--index", &index.to_string_lossy()],
    )?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no archives"),
        "{}",
        stderr(&output)
    );
    std::fs::remove_dir_all(root)
}

#[test]
fn unexotica_help_lists_index_and_browse() -> std::io::Result<()> {
    let root = stand_in_uade("unexotica-help")?;
    let output = uade_rs(&root, &["unexotica", "--help"])?;
    assert!(output.status.success());
    let help = stdout(&output);
    assert!(help.contains("index") && help.contains("browse"), "{help}");
    std::fs::remove_dir_all(root)
}
