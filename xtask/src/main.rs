// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Repo automation. Run `cargo xtask help`.
//!
//! `verify` runs every check and prints a summary, rather than stopping at the
//! first failure, so one run shows everything that needs fixing.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

/// Feature sets to build and test across the workspace: everything, CLI
/// included. The library alone is linted on its own below.
const FEATURE_SETS: &[&[&str]] = &[&["--all-features"]];

/// Branch that `mutants` diffs against when none is given.
const DEFAULT_BASE: &str = "master";

/// The emulator core must also build for the browser.
const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// The browser demo's files; `web` puts the wasm module under `pkg/`.
const WEB_ROOT: &str = "web/www";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("verify") => verify(args.iter().any(|a| a == "--semver")),
        Some("mutants") => mutants(args.get(1).map_or(DEFAULT_BASE, String::as_str)),
        Some("web") => web(),
        _ => {
            eprintln!(
                "usage:\n  \
                 cargo xtask verify [--semver]   fmt, clippy, tests, docs, wasm, deny (+ semver-checks)\n  \
                 cargo xtask mutants [BASE]      mutation-test code changed since BASE (default: {DEFAULT_BASE})\n  \
                 cargo xtask web                 build the browser demo into {WEB_ROOT}"
            );
            return ExitCode::from(2);
        }
    };
    if result {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// A check to run: a label and the cargo arguments, plus optional env vars.
struct Check {
    label: String,
    args: Vec<String>,
    env: Vec<(&'static str, &'static str)>,
}

impl Check {
    fn new(label: impl Into<String>, args: &[&str]) -> Self {
        Self {
            label: label.into(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            env: Vec::new(),
        }
    }

    fn with_env(mut self, key: &'static str, value: &'static str) -> Self {
        self.env.push((key, value));
        self
    }
}

fn verify(semver: bool) -> bool {
    let nextest = has_subcommand("nextest");
    let mut checks = vec![Check::new("fmt", &["fmt", "--all", "--", "--check"])];

    for set in FEATURE_SETS {
        let label = if set.is_empty() {
            "default features".to_owned()
        } else {
            set.join(" ")
        };
        let mut clippy = vec!["clippy", "--workspace", "--all-targets"];
        clippy.extend_from_slice(set);
        clippy.extend_from_slice(&["--", "-D", "warnings"]);
        checks.push(Check::new(format!("clippy {label}"), &clippy));

        if nextest {
            let mut run = vec!["nextest", "run", "--workspace", "--no-tests=pass"];
            run.extend_from_slice(set);
            checks.push(Check::new(format!("nextest {label}"), &run));
            // nextest does not run doctests.
            let mut doc = vec!["test", "--workspace", "--doc"];
            doc.extend_from_slice(set);
            checks.push(Check::new(format!("doctests {label}"), &doc));
        } else {
            let mut test = vec!["test", "--workspace"];
            test.extend_from_slice(set);
            checks.push(Check::new(format!("test {label}"), &test));
        }
    }

    checks.push(
        Check::new(
            "doc",
            &["doc", "--workspace", "--all-features", "--no-deps"],
        )
        .with_env("RUSTDOCFLAGS", "-D warnings"),
    );
    checks.push(Check::new(
        format!("check {WASM_TARGET}"),
        &["check", "--package", "uade", "--target", WASM_TARGET],
    ));
    checks.push(Check::new(
        format!("clippy uade-web {WASM_TARGET}"),
        &[
            "clippy",
            "--package",
            "uade-web",
            "--target",
            WASM_TARGET,
            "--",
            "-D",
            "warnings",
        ],
    ));

    let mut skipped = Vec::new();
    // The library without players, as a host that brings its own builds it.
    checks.push(Check::new(
        "clippy no default features",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--no-default-features",
            "--",
            "-D",
            "warnings",
        ],
    ));
    if has_subcommand("deny") {
        // --workspace: by default only the root package's graph is checked.
        checks.push(Check::new("deny", &["deny", "--workspace", "check"]));
    } else {
        skipped.push("deny (cargo-deny not installed)");
    }
    if has_subcommand("hack") {
        checks.push(Check::new(
            "hack each-feature",
            &[
                "hack",
                "check",
                "--workspace",
                "--each-feature",
                "--no-dev-deps",
            ],
        ));
    } else {
        skipped.push("hack (cargo-hack not installed)");
    }
    if semver {
        if has_subcommand("semver-checks") {
            checks.push(Check::new(
                "semver-checks",
                &["semver-checks", "--workspace"],
            ));
        } else {
            skipped.push("semver-checks (cargo-semver-checks not installed)");
        }
    }

    let results: Vec<(String, bool)> = checks
        .into_iter()
        .map(|check| {
            let ok = run(&check);
            (check.label, ok)
        })
        .collect();

    eprintln!("\n=== xtask verify summary ===");
    for (label, ok) in &results {
        eprintln!("{} {label}", if *ok { "PASS" } else { "FAIL" });
    }
    for s in &skipped {
        eprintln!("SKIP {s}");
    }
    results.iter().all(|(_, ok)| *ok)
}

fn mutants(base: &str) -> bool {
    if !has_subcommand("mutants") {
        eprintln!("cargo-mutants is not installed: cargo install --locked cargo-mutants");
        return false;
    }
    // Diff against the merge-base, including uncommitted changes.
    let Some(merge_base) = output("git", &["merge-base", base, "HEAD"]) else {
        eprintln!("could not find merge-base with {base}");
        return false;
    };
    let Some(diff) = output("git", &["diff", merge_base.trim()]) else {
        eprintln!("git diff failed");
        return false;
    };
    if diff.trim().is_empty() {
        eprintln!("no changes since {base}; nothing to mutate");
        return true;
    }
    let dir = PathBuf::from("target/xtask");
    let path = dir.join("mutants.diff");
    if let Err(e) = fs::create_dir_all(&dir).and_then(|()| fs::write(&path, diff)) {
        eprintln!("could not write {}: {e}", path.display());
        return false;
    }
    let path = path.to_string_lossy().into_owned();
    // Without these, the CLI's tests and the web crate's code go unmutated.
    run(&Check::new(
        "mutants",
        &[
            "mutants",
            "--in-diff",
            &path,
            "--workspace",
            "--features",
            "uade/cli",
        ],
    ))
}

/// Build the wasm module and its JavaScript glue for the demo page.
fn web() -> bool {
    let built = run(&Check::new(
        "build uade-web",
        &[
            "build",
            "--package",
            "uade-web",
            "--target",
            WASM_TARGET,
            "--release",
        ],
    ));
    if !built {
        return false;
    }
    let module = format!("target/{WASM_TARGET}/release/uade_web.wasm");
    let out_dir = format!("{WEB_ROOT}/pkg");
    // The CLI must be the version web/Cargo.toml pins. no-modules, as the
    // worker is a classic script: the userscript starts it from a blob.
    let bound = Command::new("wasm-bindgen")
        .args(["--target", "no-modules", "--out-dir", &out_dir, &module])
        .status();
    match bound {
        Ok(status) if status.success() => {
            eprintln!("serve it: python3 -m http.server -d {WEB_ROOT}");
            true
        }
        Ok(_) => false,
        Err(e) => {
            eprintln!("wasm-bindgen did not start ({e}): cargo install wasm-bindgen-cli");
            false
        }
    }
}

fn run(check: &Check) -> bool {
    eprintln!("\n--- {}: cargo {}", check.label, check.args.join(" "));
    let mut cmd = Command::new(cargo());
    cmd.args(&check.args);
    for (k, v) in &check.env {
        cmd.env(k, v);
    }
    match cmd.status() {
        Ok(status) => status.success(),
        Err(e) => {
            eprintln!("failed to start cargo: {e}");
            false
        }
    }
}

fn has_subcommand(name: &str) -> bool {
    Command::new(cargo())
        .args([name, "--version"])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn cargo() -> String {
    env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}
