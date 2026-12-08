//! Behaviour of `Machine`, observed only through its public interface.

use uade_core::{LoadError, Machine, StereoFrame};

const SILENCE: StereoFrame = StereoFrame { left: 0, right: 0 };

#[test]
fn new_machine_renders_silence() {
    let mut machine = Machine::new();
    let mut frames = [StereoFrame { left: 1, right: 1 }; 64];
    machine.render(&mut frames);
    assert!(frames.iter().all(|frame| *frame == SILENCE));
}

mod common;
use common::{
    PROGRAM_ADDRESS, Program, SAMPLE_ADDRESS, SQUARE_WAVE, extremes, rising_edges,
    start_square_wave,
};

/// Frames rendered before measuring, so DMA start-up has settled.
const SETTLE_FRAMES: usize = 100;

/// A machine playing `SQUARE_WAVE` on `channel`, already started.
fn playing_square_wave(channel: u32, volume: u16) -> Machine {
    let program = start_square_wave(Program::new(), channel, volume).branch_to_self();
    let mut machine = Machine::new();
    machine.load(PROGRAM_ADDRESS, &program.bytes()).unwrap();
    machine.load(SAMPLE_ADDRESS, &SQUARE_WAVE).unwrap();
    machine.start(PROGRAM_ADDRESS);
    machine
}

fn render_after_settling(machine: &mut Machine, count: usize) -> Vec<StereoFrame> {
    let mut settle = vec![StereoFrame::default(); SETTLE_FRAMES];
    machine.render(&mut settle);
    let mut frames = vec![StereoFrame::default(); count];
    machine.render(&mut frames);
    frames
}

#[test]
fn dma_square_wave_has_expected_period_and_amplitude() {
    let mut machine = playing_square_wave(0, 64);
    let frames = render_after_settling(&mut machine, 200);
    let left: Vec<i16> = frames.iter().map(|frame| frame.left).collect();

    // Sample $40 at full volume is half of one channel's range; a side
    // sums two channels, so it is a quarter of full scale (32768 / 4).
    assert_eq!(extremes(left.iter().copied()), (8192, -8192));

    // 8 bytes x 200 colour clocks = 1600 colour clocks = 20 frames of 80.
    let edges = rising_edges(&left);
    assert!(edges.len() >= 9, "too few cycles: {edges:?}");
    assert!(edges.windows(2).all(|pair| pair[1] - pair[0] == 20), "{edges:?}");
}

// Invariant: channels 0 and 3 go left, 1 and 2 go right.
#[test]
fn channel0_left_only_channel1_right_only() {
    for (channel, left_expected, right_expected) in [(0, true, false), (1, false, true)] {
        let mut machine = playing_square_wave(channel, 64);
        let frames = render_after_settling(&mut machine, 100);
        let left_active = frames.iter().any(|frame| frame.left != 0);
        let right_active = frames.iter().any(|frame| frame.right != 0);
        assert_eq!(
            (left_active, right_active),
            (left_expected, right_expected),
            "channel {channel}"
        );
    }
}

const HANDLER_ADDRESS: u32 = 0x3000;
/// Level 4 autovector: Paula raises audio interrupts on level 4.
const LEVEL_4_VECTOR: u32 = 0x70;
const AUDIO_CHANNEL_0_INTERRUPT: u16 = 1 << 7;

// Invariant: the CPU sees Paula's interrupt level, so an audio interrupt
// reaches a 68k handler. The handler halves channel 0's volume; the result
// is audible.
#[test]
fn audio_interrupt_reaches_handler() {
    let handler = Program::new()
        .move_word_to_absolute(32, common::register::audio_volume(0))
        .move_word_to_absolute(AUDIO_CHANNEL_0_INTERRUPT, common::register::INTERRUPT_REQUEST)
        .return_from_exception();
    // SET | master enable | audio channel 0.
    let enable_interrupt = Program::new()
        .move_word_to_absolute(0xC000 | AUDIO_CHANNEL_0_INTERRUPT, common::register::INTERRUPT_ENABLE);
    let program = start_square_wave(enable_interrupt, 0, 64)
        .move_to_status_register(0x2000) // supervisor, interrupts unmasked
        .branch_to_self();

    let mut machine = Machine::new();
    machine.load(PROGRAM_ADDRESS, &program.bytes()).unwrap();
    machine.load(SAMPLE_ADDRESS, &SQUARE_WAVE).unwrap();
    machine.load(HANDLER_ADDRESS, &handler.bytes()).unwrap();
    machine.load(LEVEL_4_VECTOR, &HANDLER_ADDRESS.to_be_bytes()).unwrap();
    machine.start(PROGRAM_ADDRESS);

    let frames = render_after_settling(&mut machine, 100);
    let left = frames.iter().map(|frame| frame.left);
    assert_eq!(extremes(left), (4096, -4096));
}

const CHIP_RAM_END: u32 = 512 * 1024;

// Invariant: a load either fits entirely in chip RAM or writes nothing.
#[test]
fn failed_load_leaves_memory_unchanged() {
    let mut reference = playing_square_wave(0, 64);
    let expected = render_after_settling(&mut reference, 100);

    let mut machine = playing_square_wave(0, 64);
    // Starts on the sample, runs past the end of chip RAM.
    let overlapping = vec![0x7F; (CHIP_RAM_END - SAMPLE_ADDRESS) as usize + 1];
    assert_eq!(
        machine.load(SAMPLE_ADDRESS, &overlapping),
        Err(LoadError::OutOfRange { address: SAMPLE_ADDRESS, length: overlapping.len() })
    );
    // Address arithmetic that would overflow `u32` must also be refused.
    assert!(machine.load(u32::MAX, &[0; 2]).is_err());
    assert_eq!(render_after_settling(&mut machine, 100), expected);
}

// Invariant: guest accesses outside chip RAM and known registers are
// harmless; the CPU keeps running.
#[test]
fn program_touching_unmapped_memory_keeps_running() {
    let unmapped = [0xF0_0000, 0xFF_FFFC, CHIP_RAM_END - 1, 0xDF_F1F0, 0xFFFF_FFFE];
    let mut program = Program::new();
    for address in unmapped {
        program = program
            .move_word_to_absolute(0x1234, address & !1)
            .move_word_from_absolute(address & !1);
    }
    let program = start_square_wave(program, 0, 64).branch_to_self();

    let mut machine = Machine::new();
    machine.load(PROGRAM_ADDRESS, &program.bytes()).unwrap();
    machine.load(SAMPLE_ADDRESS, &SQUARE_WAVE).unwrap();
    machine.start(PROGRAM_ADDRESS);

    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(extremes(frames.iter().map(|frame| frame.left)), (8192, -8192));
}

use proptest::prelude::*;

proptest! {
    // Invariant: rendering is resumable; how a stretch of frames is split
    // across calls does not change the audio.
    #[test]
    fn render_is_chunking_invariant(chunks in prop::collection::vec(1usize..64, 1..12)) {
        let total: usize = chunks.iter().sum();
        let mut whole = playing_square_wave(0, 64);
        let mut expected = vec![StereoFrame::default(); total];
        whole.render(&mut expected);

        let mut chunked = playing_square_wave(0, 64);
        let mut actual = Vec::with_capacity(total);
        for length in chunks {
            let mut part = vec![StereoFrame::default(); length];
            chunked.render(&mut part);
            actual.extend(part);
        }
        prop_assert_eq!(actual, expected);
    }
}
