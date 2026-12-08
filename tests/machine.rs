//! Behaviour of `Machine`, observed only through its public interface.

use uade_core::{Machine, StereoFrame};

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
