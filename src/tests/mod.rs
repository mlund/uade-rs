// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Tests of the bare machine, which is private to the crate.

// Shared with the integration tests, which drive the machine only through
// `Song`.
#[expect(dead_code, reason = "shared test helpers; these tests use a subset")]
#[path = "../../tests/common/mod.rs"]
mod common;
mod machine;
mod timers;
mod uae_compatibility;

/// A machine with `loads` in chip RAM and the CPU started at `entry`.
fn started_machine(entry: u32, loads: &[(u32, &[u8])]) -> Result<crate::Machine, crate::LoadError> {
    let mut machine = crate::Machine::new();
    for (address, bytes) in loads {
        machine.load(*address, bytes)?;
    }
    machine.start(entry);
    Ok(machine)
}
