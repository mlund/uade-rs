# AGENTS.md

Rules for coding agents. [CONTRIBUTING.md](CONTRIBUTING.md) applies too: a
human reviews every change.

## Workflow

Follow [rust-feature](https://github.com/mlund/claude-skills/tree/main/plugins/rust-quality/skills/rust-feature):
name the invariants, agree the seams, then red → green.

- [tdd](https://github.com/mattpocock/skills/tree/main/skills/engineering/tdd):
  test through public interfaces at agreed seams.
- [codebase-design](https://github.com/mattpocock/skills/tree/main/skills/engineering/codebase-design):
  deep modules, small interfaces.

## Code

- Idiomatic Rust: enums over flags and integers, types that make bad states
  unrepresentable.
- Comments say why, not what. Brief and terse; no history, no numbers that
  go stale.
- No panics, no `unsafe`. Suppress a lint only with
  `#[expect(..., reason = "...")]`, and a reason a sceptic would accept.
- The library builds for `wasm32-unknown-unknown`; dependencies use
  `default-features = false`.
- Every `.rs` file starts with the SPDX header (see CONTRIBUTING.md).
- `players/`, `eagleplayer.conf` and `amigasrc/` are UADE's; don't edit them.

## Checks

Linting is strict and lives in cargo config (`Cargo.toml`, `clippy.toml`,
`deny.toml`), not in prompts.

- `cargo xtask verify`: fmt, clippy, tests, docs, wasm32, `cargo deny`. Must pass.
- `cargo xtask mutants`: every surviving mutant gets a test, or a reason it
  is equivalent.

## Review ritual

On the final diff, in order, re-verifying after each:

1. `/code-review`: fix confirmed bugs.
2. `/simplify`: accept only changes that keep every invariant.
3. Adversarial review: a fresh agent, given the diff and invariants but not
   the reasoning, writes failing tests for the three likeliest ways the
   change is wrong. A failing test is a bug: keep it, fix the code.
