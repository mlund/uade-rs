# Contributing to uade-rs

Bug reports, songs that play wrong and pull requests are welcome.

## Human review

Every change is reviewed and approved by a human before it is merged. LLM
tools may help write, check or review a change, but:

- You are responsible for what you submit. Read and understand every line,
  and be ready to explain it; "the tool wrote it" is not an answer.
- An LLM review is advisory. It never replaces your own review or the
  maintainer's, and never decides on its own whether a change is merged.
- Say in the pull request when an LLM wrote a substantial part of a change.
- Don't post LLM-generated text as your own in issues or reviews.

## Before you open a pull request

- `cargo xtask verify` passes: formatting, clippy, tests, docs, the
  WebAssembly build and `cargo deny`.
- New behaviour has a test; a bug fix has a test that failed before it.
- Every `.rs` file starts with the licence header:

  ```rust
  // This file is part of uade-rs.
  // SPDX-License-Identifier: GPL-2.0-or-later
  ```

- Comments say why, not what.

## UADE's own files

`players/`, `eagleplayer.conf` and `amigasrc/` come from
[UADE](https://gitlab.com/uade-music-player/uade). Fixes to them belong
upstream; changes here only follow upstream.

## Bugs

For a song that plays wrong, first play it with C UADE (`uade123`). If C
UADE plays it wrong too, the bug is upstream: report it to
[UADE](https://gitlab.com/uade-music-player/uade/-/issues), not here.

If only uade-rs plays it wrong, give the file name and player
(`uade-rs detect`), and how the two differ.

## Licence

Contributions are licensed under the GPL, version 2 or later, as the rest of
the Rust code is.
