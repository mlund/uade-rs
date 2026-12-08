# uade-rs

Play Amiga music with UADE's EaglePlayer modules. This Rust port aims to make
UADE usable in WebAssembly and across a broad range of platforms. It uses
existing Rust libraries for the 68000 family CPU and Paula audio chip.

UADE (Unix Amiga Delitracker Emulator) replays Amiga music through an emulated
Amiga and the EaglePlayer API. See the [original UADE project](https://zakalwe.fi/uade/).

## Use

The `uade-rs` command plays modules, renders WAV files, detects players, and
lists available players:

```sh
cargo run --release -p uade-cli -- play songs/AHX.Cruisin
cargo run --release -p uade-cli -- render songs/AHX.Cruisin -o music.wav --seconds 60
cargo run --release -p uade-cli -- detect songs/AHX.Cruisin
cargo run --release -p uade-cli -- players
```

The CLI includes UADE's score and players by default. To use a separate UADE
checkout, pass `--uade-dir DIR` before the command.

The `uade-core` library provides the emulator and song rendering API without
requiring the CLI or host audio playback. The CLI's `playback` feature uses
CPAL; for WAV rendering without host audio, keep only the bundled players:

```sh
cargo run -p uade-cli --no-default-features --features bundled-players -- render songs/AHX.Cruisin -o music.wav
```

## Development

- Deep modules: small interfaces hiding much behaviour.
- No panics, no `unsafe`.
- Minimal dependencies; the core builds for WebAssembly.
- Lints and static analysis: `cargo xtask verify` (clippy, `cargo deny`, tests, docs); `cargo xtask mutants` for mutation testing.

## License

The Rust code is GPL-2.0-or-later. Bundled UADE players have mixed licenses;
see `COPYING.uade`.
