// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Checks of the CIA emulation against UADE's UAE (src/cia.c),
//! the reference real replayers were tuned on. Each test plays a tone only
//! if the guest sees what UAE would show it.

#[expect(
    dead_code,
    reason = "shared test helpers; each test binary uses a subset"
)]
mod common;

use common::{
    Channel, Cia, CiaRegister, LOUD, PROGRAM_ADDRESS, Program, SAMPLE_ADDRESS, SQUARE_WAVE, Timer,
    cia, start_looping_sample, started_machine,
};
use uade_core::{LoadError, StereoFrame};

const COLOUR_CLOCKS_PER_VIDEO_FRAME: usize = 312 * 227;
const COLOUR_CLOCKS_PER_OUTPUT_FRAME: usize = 80;

/// `cmp.b #value,address.l; beq.s *`: parks the CPU if the byte equals
/// `value`.
fn park_if_byte_equals(value: u8, address: u32) -> Vec<u8> {
    let [a0, a1, a2, a3] = address.to_be_bytes();
    vec![0x0C, 0x39, 0x00, value, a0, a1, a2, a3, 0x67, 0xFE]
}

/// Whether a tone starts within four video frames after running the
/// concatenated check `segments`; a failed check parks the CPU first.
fn tone_after(segments: &[Vec<u8>]) -> Result<bool, LoadError> {
    let mut program: Vec<u8> = segments.concat();
    program.extend(
        start_looping_sample(Program::new(), Channel::Zero, LOUD)
            .branch_to_self()
            .bytes(),
    );
    let mut machine = started_machine(
        PROGRAM_ADDRESS,
        &[(PROGRAM_ADDRESS, &program), (SAMPLE_ADDRESS, &SQUARE_WAVE)],
    )?;
    let mut frames = vec![
        StereoFrame::default();
        4 * COLOUR_CLOCKS_PER_VIDEO_FRAME / COLOUR_CLOCKS_PER_OUTPUT_FRAME
    ];
    machine.render(&mut frames);
    Ok(frames.iter().any(|frame| frame.left != 0))
}

// UAE's ReadCIAA returns the live counter for TAHI/TALO; there is no
// read latch. A replayer polling a running timer (low byte, later high
// byte) must see the high byte move.
#[test]
fn timer_high_byte_is_live_after_low_byte_read() -> Result<(), LoadError> {
    let a = |register| Cia::A.address(register);
    let setup = Program::new()
        .move_byte_to_absolute(0xFF, a(CiaRegister::TimerALow))
        .move_byte_to_absolute(0xFF, a(CiaRegister::TimerAHigh))
        .move_byte_to_absolute(0x11, a(CiaRegister::ControlA))
        .move_byte_from_absolute(a(CiaRegister::TimerALow))
        // ~4500 E-clocks later: counter is about $EExx.
        .wait_for_line(100)
        .bytes();
    let check = park_if_byte_equals(0xFF, a(CiaRegister::TimerAHigh));
    assert!(
        tone_after(&[setup, check])?,
        "timer A high byte still read $FF after 100 lines"
    );
    Ok(())
}

// UAE WriteCIAA case 5: in one-shot mode a TAHI write reloads the
// counter from the latch and (re)starts it, even while it is running.
#[test]
fn one_shot_high_byte_write_reloads_running_timer() -> Result<(), LoadError> {
    for timer in [Timer::A, Timer::B] {
        let a = |register| Cia::A.address(register);
        let checks = Program::new()
            .move_byte_to_absolute(0xFF, a(timer.latch_low()))
            .move_byte_to_absolute(0xFF, a(timer.latch_high()))
            // Start, one-shot, force load: 65536 E-clocks to go.
            .move_byte_to_absolute(
                cia::START | cia::ONE_SHOT | cia::FORCE_LOAD,
                a(timer.control()),
            )
            .move_byte_to_absolute(0x10, a(timer.latch_low()))
            .move_byte_to_absolute(0x00, a(timer.latch_high()))
            // ~450 E-clocks: the reloaded $0010 has underflowed.
            .wait_for_line(10)
            .park_unless_byte_equals(timer.underflow_event(), a(CiaRegister::InterruptControl))
            .bytes();
        assert!(
            tone_after(&[checks])?,
            "timer {timer:?}: high-byte write in one-shot mode did not restart it"
        );
    }
    Ok(())
}

// UAE's cia_wget(addr) is cia_bget(addr + 1): a word read at an even
// CIA-B address touches no chip, so it cannot clear CIA-B's ICR.
#[test]
fn word_read_at_cia_b_address_has_no_side_effect() -> Result<(), LoadError> {
    let b = |register| Cia::B.address(register);
    let checks = Program::new()
        .move_byte_to_absolute(0x10, b(CiaRegister::TimerALow))
        .move_byte_to_absolute(0x00, b(CiaRegister::TimerAHigh))
        .move_byte_to_absolute(0x19, b(CiaRegister::ControlA))
        // ~90 E-clocks: underflowed once and stopped.
        .wait_for_line(2)
        .move_word_from_absolute(b(CiaRegister::InterruptControl))
        .park_unless_byte_equals(0x01, b(CiaRegister::InterruptControl))
        .bytes();
    assert!(
        tone_after(&[checks])?,
        "word read at $BFDD00 cleared CIA-B's interrupt status"
    );
    Ok(())
}
