# Unix Amiga Delitracker Emulator in Rust

Play Amiga music with UADE's EaglePlayer modules. This Rust port aims to make
UADE usable in WebAssembly and across a broad range of platforms. It uses
existing Rust libraries for the 68000 family CPU and Paula audio chip.

UADE (Unix Amiga Delitracker Emulator) by Heikki Orsila replays Amiga music
through an emulated Amiga and the EaglePlayer API.
See the [original UADE project](https://zakalwe.fi/uade/).
`uade-rs` is an independent port, not part of the original project, and would
have been impossible without it.

## Use

The `uade-rs` command plays modules, renders WAV files, detects players, and
lists available players. Prebuilt binaries for macOS (Apple silicon and
Intel) and Windows are on the
[releases page](https://github.com/mlund/uade-rs/releases). Or install it
with the `cli` feature:

```sh
cargo install uade --features cli
uade-rs play songs/AHX.Cruisin   # +/- or 0-9 subsong, q quit
uade-rs render songs/AHX.Cruisin -o music.wav --seconds 60
uade-rs detect songs/AHX.Cruisin
uade-rs players
uade-rs unexotica   # browse and play UnExoticA (below)
```

From a checkout, use `cargo run --release --features cli -- play songs/AHX.Cruisin`.

The command includes UADE's score and players. To use a separate UADE
installation or checkout, pass `--uade-dir DIR` before the command.

### Browsing UnExoticA

[UnExoticA](https://www.exotica.org.uk/wiki/UnExoticA) collects Amiga game
and demo music, mostly in formats other than tracker modules. Its archives
are on anonymous FTP:

```sh
uade-rs unexotica          # / filter, enter open or play, +/- or 0-9 subsong, q quit
uade-rs unexotica index    # refresh the list of archives: takes minutes
```

A list of archives comes with uade-rs; `index` crawls the server for a
newer one. Browsing fetches each archive as you open it, unpacks it to a temporary
directory and keeps it there for next time. The server limits each
connection to 500 KiB/s and asks bulk downloaders to use a mirror, so
please browse rather than mirror the archive with this.

## Library

The `uade` crate provides the emulator and song rendering API, with no
command line or host audio:

```toml
[dependencies]
uade = "0.3"
```

The `players` feature (the default) builds in UADE's players, one item each
in `uade::players`, so a host links only the players it uses. A host that
loads players from elsewhere sets `default-features = false`. The `lha`
feature unpacks Amiga LHA archives in memory.

## In the browser

`web/` wraps the library for WebAssembly: open an `.lha` archive or a
module, list the files a player takes, and play them through Web Audio.
The emulator runs in a Web Worker, so booting a player never stalls the
page. To try the demo (needs `wasm-bindgen-cli` at the version pinned in
`web/Cargo.toml`):

```sh
cargo xtask web
python3 -m http.server -d web/www
```

Then open http://localhost:8000, and pick or drop a file. `?url=…` opens an
archive from a server that allows it (same origin, or CORS).

## Compared with C UADE

Gains:

- One library, no emulator process or IPC; builds for WebAssembly.
- Per-channel output and structured song info.
- No `unsafe`; player file paths cannot climb out with `..`.
- Players built in; macOS and Windows binaries.
- Browses and plays UnExoticA, unpacking its LHA archives.
- `play` and the browser go through every subsong.

Missing:

- Song end by timeout (silence, subsong, song), and rendering every subsong.
- eagleplayer.conf's `always_ends`, `never_ends`, `speed_hack` and `ntsc`;
  timing is PAL only.
- `uade.conf`, `song.conf`, the song-length database and RMC files.
- Most of `uade123`'s options, and uadefs, uadesimple and the Python
  bindings.

The CPU is the `m68k` crate's 68020 and Paula is emu198x's, not UAE's, so
timing and sound may differ.

## Development

- Deep modules: small interfaces hiding much behaviour.
- No panics, no `unsafe`.
- Minimal dependencies; the library builds for WebAssembly.
- Strict lints and static analysis: `cargo xtask verify` (clippy, `cargo deny`, tests, docs); `cargo xtask mutants` for mutation testing.
- The initial v0.1.0 port took roughly one working day for a LLM assisted human;
  see [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) for house rules.

## License

The Rust code is GPL-2.0-or-later. UADE's score, built into the library, is
LGPL. UADE's players have mixed licenses; see `COPYING.uade`.
