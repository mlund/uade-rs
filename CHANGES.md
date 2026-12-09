# Changes

Each release names the [C UADE](https://gitlab.com/uade-music-player/uade)
commit its `players/`, `eagleplayer.conf` and `amigasrc/score/` come from.
Upstream changes since then:

```sh
git -C path/to/uade log <commit>..origin/master -- players eagleplayer.conf amigasrc/score
```

## 0.3.0

Upstream: `22ab77628d13f35af716e1d75072edfbbd30d858` (2026-11-29).

- Smaller API. Breaking: `Machine` and `LoadError`, `PlayerSetting` with
  `Player::settings`, and `CompanionPath::parse` are no longer public.
  `Machine::FRAMES_PER_SECOND` is now `uade::FRAMES_PER_SECOND`.

## 0.2.0

Upstream: `22ab77628d13f35af716e1d75072edfbbd30d858` (2026-11-29).

- One `uade` crate, ready for crates.io. `players` feature (default): the
  players built in, one item each, so a host links only those it uses.
  `cli` feature: the `uade-rs` command.
- `uade::SCORE` built in; a `--uade-dir` without a score uses it.

## 0.1.0

Upstream: `22ab77628d13f35af716e1d75072edfbbd30d858` (2026-11-29).

- First release: a pure-Rust UADE that plays, renders and detects Amiga
  music with UADE's players. Binaries for macOS and Windows.
