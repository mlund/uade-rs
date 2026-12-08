//! Behaviour of `Machine`, observed only through its public interface.

mod common;

use common::{
    Channel, PROGRAM_ADDRESS, Program, SAMPLE_ADDRESS, SQUARE_WAVE, extremes, register,
    rising_edges, start_square_wave, status,
};
use proptest::prelude::*;
use uade_core::{LoadError, Machine, StereoFrame};

const SILENCE: StereoFrame = StereoFrame { left: 0, right: 0 };

/// Frames rendered before measuring, so DMA start-up has settled.
const SETTLE_FRAMES: usize = 100;

/// A machine with `loads` in chip RAM and the CPU started at `entry`.
fn started_machine(entry: u32, loads: &[(u32, &[u8])]) -> Result<Machine, LoadError> {
    let mut machine = Machine::new();
    for (address, bytes) in loads {
        machine.load(*address, bytes)?;
    }
    machine.start(entry);
    Ok(machine)
}

/// A machine running `program` with `SQUARE_WAVE` in chip RAM.
fn running_with_square_wave(program: &Program) -> Result<Machine, LoadError> {
    started_machine(
        PROGRAM_ADDRESS,
        &[
            (PROGRAM_ADDRESS, &program.bytes()),
            (SAMPLE_ADDRESS, &SQUARE_WAVE),
        ],
    )
}

/// A machine playing `SQUARE_WAVE` on `channel`.
fn playing_square_wave(channel: Channel, volume: u16) -> Result<Machine, LoadError> {
    running_with_square_wave(&start_square_wave(Program::new(), channel, volume).branch_to_self())
}

fn render_after_settling(machine: &mut Machine, count: usize) -> Vec<StereoFrame> {
    let mut settle = vec![StereoFrame::default(); SETTLE_FRAMES];
    machine.render(&mut settle);
    let mut frames = vec![StereoFrame::default(); count];
    machine.render(&mut frames);
    frames
}

fn left_extremes(frames: &[StereoFrame]) -> (i16, i16) {
    extremes(frames.iter().map(|frame| frame.left))
}

#[test]
fn new_machine_renders_silence() {
    let mut machine = Machine::new();
    let mut frames = [StereoFrame { left: 1, right: 1 }; 64];
    machine.render(&mut frames);
    assert!(frames.iter().all(|frame| *frame == SILENCE));
}

#[test]
fn dma_square_wave_has_expected_period_and_amplitude() -> Result<(), LoadError> {
    let mut machine = playing_square_wave(Channel::Zero, 64)?;
    let frames = render_after_settling(&mut machine, 200);

    // Sample $40 at full volume is half of one channel's range; a side
    // sums two channels, so it is a quarter of full scale (32768 / 4).
    assert_eq!(left_extremes(&frames), (8192, -8192));

    // 8 bytes x 200 colour clocks = 1600 colour clocks = 20 frames of 80.
    let left: Vec<i16> = frames.iter().map(|frame| frame.left).collect();
    let edges = rising_edges(&left);
    assert!(edges.len() >= 9, "too few cycles: {edges:?}");
    assert!(
        edges.windows(2).all(|pair| pair[1] - pair[0] == 20),
        "{edges:?}"
    );
    Ok(())
}

// Invariant: channels 0 and 3 go left, 1 and 2 go right.
#[test]
fn channels_zero_and_three_left_one_and_two_right() -> Result<(), LoadError> {
    for channel in Channel::ALL {
        let on_left = matches!(channel, Channel::Zero | Channel::Three);
        let (left_expected, right_expected) = (on_left, !on_left);
        let mut machine = playing_square_wave(channel, 64)?;
        let frames = render_after_settling(&mut machine, 100);
        let left_active = frames.iter().any(|frame| frame.left != 0);
        let right_active = frames.iter().any(|frame| frame.right != 0);
        assert_eq!(
            (left_active, right_active),
            (left_expected, right_expected),
            "{channel:?}"
        );
    }
    Ok(())
}

const HANDLER_ADDRESS: u32 = 0x3000;
/// Level 4 autovector: Paula raises audio interrupts on level 4.
const LEVEL_4_VECTOR: u32 = 0x70;

// Invariant: the CPU sees Paula's interrupt level, so an audio interrupt
// reaches a 68k handler. The handler halves channel 0's volume; the result
// is audible.
#[test]
fn audio_interrupt_reaches_handler() -> Result<(), LoadError> {
    let handler = Program::new()
        .move_word_to_absolute(32, register::audio_volume(Channel::Zero))
        .move_word_to_absolute(Channel::Zero.interrupt_bit(), register::INTERRUPT_REQUEST)
        .return_from_exception();
    let enable_interrupt = Program::new().move_word_to_absolute(
        register::SET | register::INTERRUPT_MASTER_ENABLE | Channel::Zero.interrupt_bit(),
        register::INTERRUPT_ENABLE,
    );
    let program = start_square_wave(enable_interrupt, Channel::Zero, 64)
        .move_to_status_register(status::SUPERVISOR_INTERRUPTS_ENABLED)
        .branch_to_self();

    let mut machine = started_machine(
        PROGRAM_ADDRESS,
        &[
            (PROGRAM_ADDRESS, &program.bytes()),
            (SAMPLE_ADDRESS, &SQUARE_WAVE),
            (HANDLER_ADDRESS, &handler.bytes()),
            (LEVEL_4_VECTOR, &HANDLER_ADDRESS.to_be_bytes()),
        ],
    )?;

    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(left_extremes(&frames), (4096, -4096));
    Ok(())
}

// Invariant: a load either fits entirely in chip RAM or writes nothing.
#[test]
fn failed_load_leaves_memory_unchanged() -> Result<(), LoadError> {
    let mut reference = playing_square_wave(Channel::Zero, 64)?;
    let expected = render_after_settling(&mut reference, 100);

    let mut machine = playing_square_wave(Channel::Zero, 64)?;
    // Starts on the sample, runs past the end of chip RAM.
    let overlapping = vec![0x7F; (Machine::CHIP_RAM_BYTES - SAMPLE_ADDRESS) as usize + 1];
    assert_eq!(
        machine.load(SAMPLE_ADDRESS, &overlapping),
        Err(LoadError::OutOfRange {
            address: SAMPLE_ADDRESS,
            length: overlapping.len()
        })
    );
    // Address arithmetic that would overflow `u32` must also be refused.
    assert!(machine.load(u32::MAX, &[0; 2]).is_err());
    assert_eq!(render_after_settling(&mut machine, 100), expected);
    Ok(())
}

// Invariant: guest accesses outside chip RAM and known registers are
// harmless; the CPU keeps running.
#[test]
fn program_touching_unmapped_memory_keeps_running() -> Result<(), LoadError> {
    let unmapped = [0xF0_0000, 0xFF_FFFC, 0xDF_F1F0, 0xFFFF_FFFE];
    let mut program = Program::new();
    for address in unmapped {
        program = program
            .move_word_to_absolute(0x1234, address)
            .move_word_from_absolute(address);
    }
    let program = start_square_wave(program, Channel::Zero, 64).branch_to_self();

    let mut machine = running_with_square_wave(&program)?;
    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(left_extremes(&frames), (8192, -8192));
    Ok(())
}

proptest! {
    // Invariant: rendering is resumable; how a stretch of frames is split
    // across calls does not change the audio.
    #[test]
    fn render_is_chunking_invariant(chunks in prop::collection::vec(1usize..64, 1..12)) {
        let fail = |error: LoadError| TestCaseError::fail(error.to_string());
        let total: usize = chunks.iter().sum();
        let mut whole = playing_square_wave(Channel::Zero, 64).map_err(fail)?;
        let mut expected = vec![StereoFrame::default(); total];
        whole.render(&mut expected);

        let mut chunked = playing_square_wave(Channel::Zero, 64).map_err(fail)?;
        let mut actual = Vec::with_capacity(total);
        for length in chunks {
            let mut part = vec![StereoFrame::default(); length];
            chunked.render(&mut part);
            actual.extend(part);
        }
        prop_assert_eq!(actual, expected);
    }
}

// `start` restarts the chipset too: nothing from the previous run plays on.
#[test]
fn restart_silences_previous_run() -> Result<(), LoadError> {
    let mut machine = playing_square_wave(Channel::Zero, 64)?;
    render_after_settling(&mut machine, 10);

    let idle = Program::new().branch_to_self();
    machine.load(PROGRAM_ADDRESS, &idle.bytes())?;
    machine.start(PROGRAM_ADDRESS);
    let frames = render_after_settling(&mut machine, 100);
    assert!(frames.iter().all(|frame| *frame == SILENCE));
    Ok(())
}
