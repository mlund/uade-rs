// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Interrupt sources replayers time music by: the vertical blank and the
//! CIA timers. Observed through `Machine` only: a handler counts
//! interrupts in chip RAM, and the program starts a tone once the count is
//! reached, so the tone's start time measures the interrupt rate.

#[expect(
    dead_code,
    reason = "shared test helpers; each test binary uses a subset"
)]
mod common;

use common::{
    Channel, Cia, CiaRegister, HANDLER_ADDRESS, LOUD, PROGRAM_ADDRESS, Program, SAMPLE_ADDRESS,
    SQUARE_WAVE, Timer, cia, dma_startup_frames, register, start_looping_sample, started_machine,
    status,
};
use proptest::prelude::*;
use uade_core::{LoadError, Machine, StereoFrame};

const COUNTER_ADDRESS: u32 = 0x3100;
const LEVEL_3_VECTOR: u32 = 0x6C;

/// Colour clocks in one PAL frame: 312 lines of 227.
const COLOUR_CLOCKS_PER_VIDEO_FRAME: u64 = 312 * 227;
/// The CIAs count E-clock pulses, one every 5 colour clocks.
const COLOUR_CLOCKS_PER_E_CLOCK: u64 = 5;
const COLOUR_CLOCKS_PER_OUTPUT_FRAME: u64 = 80;

/// How an interrupt source is set up and how its handler acknowledges it.
struct InterruptSource {
    /// Runs before interrupts are unmasked.
    setup: Program,
    vector: u32,
    /// Interrupt enable bits, besides the master enable.
    enable: u16,
    /// The handler's acknowledgement, which must clear the request.
    acknowledge: Program,
}

/// A machine whose handler counts `source`'s interrupts and whose program
/// starts a tone on channel 0 once `count` have been taken.
fn tone_after_interrupts(source: InterruptSource, count: u16) -> Result<Machine, LoadError> {
    counting_interrupts(source, tone_at_count(count).branch_to_self())
}

/// Wait until `count` interrupts have been taken, then start the tone.
fn tone_at_count(count: u16) -> Program {
    start_looping_sample(
        Program::new().wait_until_word_equals(count, COUNTER_ADDRESS),
        Channel::Zero,
        LOUD,
    )
}

/// A machine whose handler counts `source`'s interrupts at
/// `COUNTER_ADDRESS`, running `program` once interrupts are enabled.
fn counting_interrupts(source: InterruptSource, program: Program) -> Result<Machine, LoadError> {
    let program = source
        .setup
        .move_word_to_absolute(
            register::SET | register::INTERRUPT_MASTER_ENABLE | source.enable,
            register::INTERRUPT_ENABLE,
        )
        .move_to_status_register(status::SUPERVISOR_INTERRUPTS_ENABLED)
        .then(program);
    let handler = source
        .acknowledge
        .increment_word_at_absolute(COUNTER_ADDRESS)
        .return_from_exception();

    let (program, handler) = (program.bytes(), handler.bytes());
    let vector = HANDLER_ADDRESS.to_be_bytes();
    started_machine(
        PROGRAM_ADDRESS,
        &[
            (PROGRAM_ADDRESS, &program),
            (SAMPLE_ADDRESS, &SQUARE_WAVE),
            (HANDLER_ADDRESS, &handler),
            (source.vector, &vector),
        ],
    )
}

fn vertical_blank() -> InterruptSource {
    InterruptSource {
        setup: Program::new(),
        vector: LEVEL_3_VECTOR,
        enable: register::VERTICAL_BLANK,
        acknowledge: clear_request(register::VERTICAL_BLANK),
    }
}

/// Short enough that an off-by-one in the period adds up to many frames
/// over `TIMER_COUNT` underflows.
const LATCH: u16 = 99;
const TIMER_COUNT: u16 = 1000;

/// `chip`'s `timer` started from `latch` with `control` bits, `mask` bits
/// enabled in the CIA's interrupt control, and interrupts acknowledged by
/// reading that register.
fn cia_timer(chip: Cia, timer: Timer, latch: u16, control: u8, mask: u8) -> InterruptSource {
    let setup = Program::new()
        .then(load_latch(chip, timer, latch))
        .move_byte_to_absolute(cia::SET | mask, chip.address(CiaRegister::InterruptControl))
        .move_byte_to_absolute(
            control | cia::START | cia::FORCE_LOAD,
            chip.address(timer.control()),
        );
    acknowledged_by_reading(chip, setup)
}

/// Write a timer's latch, low byte first as the chip requires.
fn load_latch(chip: Cia, timer: Timer, latch: u16) -> Program {
    let [high, low] = latch.to_be_bytes();
    Program::new()
        .move_byte_to_absolute(low, chip.address(timer.latch_low()))
        .move_byte_to_absolute(high, chip.address(timer.latch_high()))
}

fn acknowledged_by_reading(chip: Cia, setup: Program) -> InterruptSource {
    InterruptSource {
        setup,
        vector: chip.vector(),
        enable: chip.interrupt_bit(),
        acknowledge: Program::new()
            .move_byte_from_absolute(chip.address(CiaRegister::InterruptControl))
            .then(clear_request(chip.interrupt_bit())),
    }
}

fn clear_request(bits: u16) -> Program {
    Program::new().move_word_to_absolute(bits, register::INTERRUPT_REQUEST)
}

/// Colour clocks for `count` underflows of a timer reloading from `latch`:
/// it counts `latch` down to zero, and underflows on the pulse after.
fn timer_colour_clocks(latch: u16, count: u16) -> u64 {
    u64::from(count) * (u64::from(latch) + 1) * COLOUR_CLOCKS_PER_E_CLOCK
}

/// Index of the first frame with sound on the left, rendering at most
/// `limit` frames.
fn first_sound(machine: &mut Machine, limit: usize) -> Option<usize> {
    let mut frames = vec![StereoFrame::default(); limit];
    machine.render(&mut frames);
    frames.iter().position(|frame| frame.left != 0)
}

/// Output frame by which `colour_clocks` have elapsed.
fn frame_at(colour_clocks: u64) -> usize {
    colour_clocks.div_ceil(COLOUR_CLOCKS_PER_OUTPUT_FRAME) as usize
}

/// Assert the tone began as if the count was reached after
/// `colour_clocks`, allowing for DMA start-up.
fn assert_tone_after(machine: &mut Machine, colour_clocks: u64) {
    let expected = frame_at(colour_clocks);
    let first = first_sound(machine, expected + 100);
    assert!(
        first.is_some_and(|first| (expected..=expected + dma_startup_frames()).contains(&first)),
        "expected the tone near frame {expected}, got {first:?}"
    );
}

// Invariant: vertical blank is requested once per 312-line frame.
#[test]
fn vertical_blank_interrupt_runs_fifty_times_per_second() -> Result<(), LoadError> {
    let count = 10;
    let mut machine = tone_after_interrupts(vertical_blank(), count)?;
    let expected = u64::from(count) * COLOUR_CLOCKS_PER_VIDEO_FRAME;
    assert_tone_after(&mut machine, expected);
    Ok(())
}

#[test]
fn vertical_blank_not_taken_when_disabled() -> Result<(), LoadError> {
    let mut source = vertical_blank();
    source.enable = 0;
    let mut machine = tone_after_interrupts(source, 1)?;
    let first = first_sound(&mut machine, frame_at(3 * COLOUR_CLOCKS_PER_VIDEO_FRAME));
    assert_eq!(first, None);
    Ok(())
}

// Invariant: a running timer underflows every `latch + 1` E-clocks.
#[test]
fn cia_timer_interrupt_period_matches_latch() -> Result<(), LoadError> {
    let mut machine = tone_after_interrupts(
        cia_timer(Cia::A, Timer::A, LATCH, 0, cia::TIMER_A),
        TIMER_COUNT,
    )?;
    let expected = timer_colour_clocks(LATCH, TIMER_COUNT);
    assert_tone_after(&mut machine, expected);
    Ok(())
}

// Invariant: an underflow interrupts only if its interrupt-control mask bit
// is set.
#[test]
fn masked_cia_timer_does_not_interrupt() -> Result<(), LoadError> {
    let mut machine = tone_after_interrupts(cia_timer(Cia::A, Timer::A, LATCH, 0, 0), 1)?;
    let first = first_sound(&mut machine, frame_at(timer_colour_clocks(LATCH, 100)));
    assert_eq!(first, None);
    Ok(())
}

// Invariant: a one-shot timer stops after its first underflow. A second
// interrupt would silence the tone.
#[test]
fn one_shot_timer_fires_once() -> Result<(), LoadError> {
    let source = cia_timer(Cia::A, Timer::A, LATCH, cia::ONE_SHOT, cia::TIMER_A);
    assert!(tone_survives_second_interrupt(source)?, "tone was silenced");
    Ok(())
}

// Invariant: only events request interrupts. A one-shot timer stopped at
// zero (latch 0) with its event left pending — the handler never reads the
// chip — must not request again on every E-clock.
#[test]
fn stopped_timer_with_pending_event_requests_nothing_more() -> Result<(), LoadError> {
    let chip = Cia::A;
    let mut source = cia_timer(chip, Timer::A, 0, cia::ONE_SHOT, cia::TIMER_A);
    source.acknowledge = clear_request(chip.interrupt_bit());
    assert!(tone_survives_second_interrupt(source)?, "interrupted again");
    Ok(())
}

/// Whether a tone started at the first interrupt is still playing long
/// after; a second interrupt silences it.
fn tone_survives_second_interrupt(source: InterruptSource) -> Result<bool, LoadError> {
    let program = tone_at_count(1)
        .wait_until_word_equals(2, COUNTER_ADDRESS)
        .move_word_to_absolute(0, register::audio_volume(Channel::Zero))
        .branch_to_self();
    let mut machine = counting_interrupts(source, program)?;
    let mut frames = vec![StereoFrame::default(); frame_at(timer_colour_clocks(LATCH, 100))];
    machine.render(&mut frames);
    let tail = frames.get(frames.len() - 100..).unwrap_or_default();
    Ok(tail.iter().any(|frame| frame.left != 0))
}

// Invariant: CIA-B raises the level-6 interrupt at the same period as CIA-A.
#[test]
fn cia_b_timer_interrupts_at_level_6() -> Result<(), LoadError> {
    let mut machine = tone_after_interrupts(
        cia_timer(Cia::B, Timer::A, LATCH, 0, cia::TIMER_A),
        TIMER_COUNT,
    )?;
    let expected = timer_colour_clocks(LATCH, TIMER_COUNT);
    assert_tone_after(&mut machine, expected);
    Ok(())
}

// Timer B set to count timer A underflows once per
// `(latch B + 1)` of them.
#[test]
fn timer_b_counts_timer_a_underflows() -> Result<(), LoadError> {
    let chip = Cia::A;
    let timer_b_latch = 9;
    let setup = Program::new()
        .then(load_latch(chip, Timer::A, LATCH))
        .then(load_latch(chip, Timer::B, timer_b_latch))
        .move_byte_to_absolute(
            cia::SET | cia::TIMER_B,
            chip.address(CiaRegister::InterruptControl),
        )
        .move_byte_to_absolute(
            cia::COUNT_TIMER_A_UNDERFLOWS | cia::START | cia::FORCE_LOAD,
            chip.address(CiaRegister::ControlB),
        )
        .move_byte_to_absolute(
            cia::START | cia::FORCE_LOAD,
            chip.address(CiaRegister::ControlA),
        );
    let count = 50;
    let mut machine = tone_after_interrupts(acknowledged_by_reading(chip, setup), count)?;
    let expected = timer_colour_clocks(LATCH, count * (timer_b_latch + 1));
    assert_tone_after(&mut machine, expected);
    Ok(())
}

proptest! {
    // Each case renders thousands of frames; fewer cases keep the suite quick.
    #![proptest_config(ProptestConfig::with_cases(32))]

    // Invariant: rendering stays resumable with timer and vertical-blank
    // interrupts arriving mid-call.
    #[test]
    fn render_with_interrupts_is_chunking_invariant(
        chunks in prop::collection::vec(1usize..400, 1..12),
    ) {
        let machine = || {
            let mut source = cia_timer(Cia::B, Timer::A, LATCH, 0, cia::TIMER_A);
            source.enable |= register::VERTICAL_BLANK;
            source.acknowledge = source.acknowledge.then(clear_request(register::VERTICAL_BLANK));
            tone_after_interrupts(source, 40)
        };
        let fail = |error: LoadError| TestCaseError::fail(error.to_string());
        let mut whole = machine().map_err(fail)?;
        let mut expected = vec![StereoFrame::default(); chunks.iter().sum()];
        whole.render(&mut expected);

        let mut chunked = machine().map_err(fail)?;
        let mut actual = Vec::new();
        for length in chunks {
            let mut part = vec![StereoFrame::default(); length];
            chunked.render(&mut part);
            actual.extend(part);
        }
        prop_assert_eq!(actual, expected);
    }
}

// Invariant: each underflow interrupts once, even if the handler clears the
// request before reading the CIA (the CIA's line is still active until
// then; only its rising edge may request an interrupt).
#[test]
fn cia_interrupt_cleared_before_acknowledging_runs_handler_once() -> Result<(), LoadError> {
    let chip = Cia::A;
    let mut source = cia_timer(chip, Timer::A, LATCH, 0, cia::TIMER_A);
    let mut acknowledge = clear_request(chip.interrupt_bit());
    // Long enough for E-clock pulses to pass while the line is active.
    for _ in 0..8 {
        acknowledge = acknowledge.no_operation();
    }
    source.acknowledge =
        acknowledge.move_byte_from_absolute(chip.address(CiaRegister::InterruptControl));
    let mut machine = tone_after_interrupts(source, TIMER_COUNT)?;
    let expected = timer_colour_clocks(LATCH, TIMER_COUNT);
    assert_tone_after(&mut machine, expected);
    Ok(())
}

/// Plays the tone only if every check in `checks` passes; a failed check
/// parks the CPU before the tone starts.
fn tone_if(checks: Program) -> Result<Option<usize>, LoadError> {
    let program = start_looping_sample(checks, Channel::Zero, LOUD)
        .branch_to_self()
        .bytes();
    let mut machine = started_machine(
        PROGRAM_ADDRESS,
        &[(PROGRAM_ADDRESS, &program), (SAMPLE_ADDRESS, &SQUARE_WAVE)],
    )?;
    Ok(first_sound(
        &mut machine,
        4 * frame_at(COLOUR_CLOCKS_PER_VIDEO_FRAME),
    ))
}

// Ports with every line set as output, and the serial data register, read
// back what was written, on both chips.
#[test]
fn cia_data_registers_read_back_what_was_written() -> Result<(), LoadError> {
    let mut checks = Program::new();
    for (chip, value) in [(Cia::A, 0x5A), (Cia::B, 0xA5)] {
        checks = checks
            .move_byte_to_absolute(0xFF, chip.address(CiaRegister::PortADirection))
            .move_byte_to_absolute(0xFF, chip.address(CiaRegister::PortBDirection))
            .park_unless_byte_equals(0xFF, chip.address(CiaRegister::PortADirection))
            .park_unless_byte_equals(0xFF, chip.address(CiaRegister::PortBDirection));
        for register in [
            CiaRegister::PortA,
            CiaRegister::PortB,
            CiaRegister::SerialData,
        ] {
            checks = checks
                .move_byte_to_absolute(value, chip.address(register))
                .park_unless_byte_equals(value, chip.address(register));
        }
    }
    assert!(tone_if(checks)?.is_some(), "a register did not read back");
    Ok(())
}

/// Set a CIA's time-of-day counter: high byte first, as writing it stops
/// the counter, and low byte last, which restarts it.
fn set_time_of_day(chip: Cia, [high, middle, low]: [u8; 3]) -> Program {
    Program::new()
        .move_byte_to_absolute(high, chip.address(CiaRegister::TimeOfDayHigh))
        .move_byte_to_absolute(middle, chip.address(CiaRegister::TimeOfDayMiddle))
        .move_byte_to_absolute(low, chip.address(CiaRegister::TimeOfDayLow))
}

// CIA-A's time of day counts frames and CIA-B's counts lines.
#[test]
fn time_of_day_counts_frames_and_lines() -> Result<(), LoadError> {
    // Zeroed during line 0, so reaching line 0x10 takes 16 line starts.
    let mut checks = set_time_of_day(Cia::A, [0x12, 0x34, 0])
        .then(set_time_of_day(Cia::B, [0, 0, 0]))
        .wait_for_line(0x10)
        .park_unless_byte_equals(0x10, Cia::B.address(CiaRegister::TimeOfDayLow));
    // Each pass reaches line 100 then 200; from the second pass on, it
    // crosses a frame start in between.
    for _ in 0..3 {
        checks = checks.wait_for_line(100).wait_for_line(200);
    }
    // Reading the high byte latches the count until the low byte is read.
    let checks = checks
        .park_unless_byte_equals(0x12, Cia::A.address(CiaRegister::TimeOfDayHigh))
        .park_unless_byte_equals(0x34, Cia::A.address(CiaRegister::TimeOfDayMiddle))
        .park_unless_byte_equals(2, Cia::A.address(CiaRegister::TimeOfDayLow));
    assert!(tone_if(checks)?.is_some(), "a counter was wrong");
    Ok(())
}

// Invariant (as UAE): every new underflow requests an interrupt, so a
// request cleared without reading the CIA is not lost for good.
#[test]
fn cia_request_cleared_without_reading_is_raised_by_next_underflow() -> Result<(), LoadError> {
    let chip = Cia::A;
    let mut source = cia_timer(chip, Timer::A, LATCH, 0, cia::TIMER_A);
    // Line 3 is 681 colour clocks in: one underflow (every 500) has
    // happened. Then clear every request without
    // reading the CIA, as some replayers' init code does.
    source.setup = source.setup.wait_for_line(3).then(clear_request(0x7FFF));
    let mut machine = tone_after_interrupts(source, TIMER_COUNT)?;
    // The first underflow's request was cleared; the next ones count.
    let expected = timer_colour_clocks(LATCH, TIMER_COUNT + 1);
    assert_tone_after(&mut machine, expected);
    Ok(())
}

// The RESET instruction stops the CIAs' timers and masks their interrupts.
#[test]
fn reset_instruction_stops_cia_timers() -> Result<(), LoadError> {
    let chip = Cia::A;
    let source = cia_timer(chip, Timer::A, LATCH, 0, cia::TIMER_A);
    let program = Program::new()
        .wait_until_word_equals(1, COUNTER_ADDRESS)
        .reset_devices()
        .move_word_to_absolute(
            register::SET | register::INTERRUPT_MASTER_ENABLE | chip.interrupt_bit(),
            register::INTERRUPT_ENABLE,
        )
        .then(tone_at_count(2))
        .branch_to_self();
    let mut machine = counting_interrupts(source, program)?;
    let first = first_sound(&mut machine, frame_at(timer_colour_clocks(LATCH, 100)));
    assert_eq!(first, None);
    Ok(())
}

// Timer B counting E-clocks on its own (as ProTracker-style replayers use
// CIA-B timer B) keeps the same period rule.
#[test]
fn timer_b_interrupt_period_matches_latch() -> Result<(), LoadError> {
    let source = cia_timer(Cia::B, Timer::B, LATCH, 0, Timer::B.underflow_event());
    let mut machine = tone_after_interrupts(source, TIMER_COUNT)?;
    assert_tone_after(&mut machine, timer_colour_clocks(LATCH, TIMER_COUNT));
    Ok(())
}

// UAE reloads on a high-byte write only in one-shot mode; a continuous
// timer rewritten while running keeps counting.
#[test]
fn continuous_timer_keeps_counting_through_high_byte_writes() -> Result<(), LoadError> {
    let chip = Cia::A;
    let source = cia_timer(chip, Timer::A, LATCH, 0, cia::TIMER_A);
    let rewrite = Program::new().move_byte_to_absolute(0, chip.address(CiaRegister::TimerAHigh));
    let program = Program::new()
        .repeat_until_word_equals(rewrite, TIMER_COUNT, COUNTER_ADDRESS)
        .then(tone_at_count(TIMER_COUNT))
        .branch_to_self();
    let mut machine = counting_interrupts(source, program)?;
    assert_tone_after(&mut machine, timer_colour_clocks(LATCH, TIMER_COUNT));
    Ok(())
}

/// `chip`'s time-of-day alarm set `line` lines ahead, its interrupt
/// enabled, acknowledged by reading the chip. Set during line 0.
fn alarm_at_line(chip: Cia, line: u8) -> InterruptSource {
    let setup = Program::new()
        .move_byte_to_absolute(cia::WRITE_ALARM, chip.address(CiaRegister::ControlB))
        .then(set_time_of_day(chip, [0, 0, line]))
        .move_byte_to_absolute(0, chip.address(CiaRegister::ControlB))
        .then(set_time_of_day(chip, [0, 0, 0]))
        .move_byte_to_absolute(
            cia::SET | cia::ALARM,
            chip.address(CiaRegister::InterruptControl),
        );
    acknowledged_by_reading(chip, setup)
}

// A time-of-day alarm requests an interrupt when the count reaches it.
#[test]
fn time_of_day_alarm_interrupts() -> Result<(), LoadError> {
    let alarm_line = 0x40;
    let mut machine = tone_after_interrupts(alarm_at_line(Cia::B, alarm_line), 1)?;
    assert_tone_after(
        &mut machine,
        u64::from(alarm_line) * COLOUR_CLOCKS_PER_VIDEO_FRAME / 312,
    );
    Ok(())
}

// Invariant: an event left pending (the handler clears the request but
// never reads the chip) is requested again once per new event, not on
// every E-clock in between.
#[test]
fn pending_event_is_requested_once_per_underflow() -> Result<(), LoadError> {
    for timer in [Timer::A, Timer::B] {
        let chip = Cia::B;
        let mut source = cia_timer(chip, timer, LATCH, 0, timer.underflow_event());
        source.acknowledge = clear_request(chip.interrupt_bit());
        let count = 100;
        let mut machine = tone_after_interrupts(source, count)?;
        assert_tone_after(&mut machine, timer_colour_clocks(LATCH, count));
    }
    Ok(())
}

// Invariant: a time-of-day alarm is one event, requested once, even when
// the handler leaves it pending.
#[test]
fn time_of_day_alarm_requests_once() -> Result<(), LoadError> {
    let chip = Cia::B;
    let mut source = alarm_at_line(chip, 0x40);
    source.acknowledge = clear_request(chip.interrupt_bit());
    assert!(tone_survives_second_interrupt(source)?, "interrupted again");
    Ok(())
}
