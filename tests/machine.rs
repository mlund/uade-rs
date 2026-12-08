//! Behaviour of `Machine`, observed only through its public interface.

mod common;

use common::{
    Channel, PROGRAM_ADDRESS, Program, SAMPLE_ADDRESS, SQUARE_WAVE, extremes, positive_peaks,
    register, rising_edges, start_square_wave, status,
};
use proptest::prelude::*;
use uade_core::{LoadError, Machine, StereoFrame};

const SILENCE: StereoFrame = StereoFrame { left: 0, right: 0 };

/// Frames rendered before measuring, so DMA start-up has settled.
const SETTLE_FRAMES: usize = 100;

const HANDLER_ADDRESS: u32 = 0x3000;
/// Level 4 autovector: Paula raises audio interrupts on level 4.
const LEVEL_4_VECTOR: u32 = 0x70;
const ADDRESS_ERROR_VECTOR: u32 = 0x0C;

const LOUD: u16 = 64;
const QUIET: u16 = 32;

/// Frames per PAL scan line: 227 colour clocks / 80.
const FRAMES_PER_LINE: f64 = 227.0 / 80.0;
const AWAITED_LINE: u8 = 0x80;

/// A machine with `loads` in chip RAM and the CPU started at `entry`.
fn started_machine(entry: u32, loads: &[(u32, &[u8])]) -> Result<Machine, LoadError> {
    let mut machine = Machine::new();
    for (address, bytes) in loads {
        machine.load(*address, bytes)?;
    }
    machine.start(entry);
    Ok(machine)
}

/// A machine running `program` with `SQUARE_WAVE` in chip RAM, plus `extra`.
fn running_with_square_wave(
    program: &Program,
    extra: &[(u32, &[u8])],
) -> Result<Machine, LoadError> {
    let program = program.bytes();
    let mut loads: Vec<(u32, &[u8])> =
        vec![(PROGRAM_ADDRESS, &program), (SAMPLE_ADDRESS, &SQUARE_WAVE)];
    loads.extend_from_slice(extra);
    started_machine(PROGRAM_ADDRESS, &loads)
}

/// A machine playing `SQUARE_WAVE` on `channel`.
fn playing_square_wave(channel: Channel, volume: u16) -> Result<Machine, LoadError> {
    let program = start_square_wave(Program::new(), channel, volume).branch_to_self();
    running_with_square_wave(&program, &[])
}

/// A machine playing `SQUARE_WAVE` on channel 0 with its audio interrupt
/// enabled and served by `handler`.
fn square_wave_with_audio_interrupt(
    handler: &Program,
    volume: u16,
    extra: &[(u32, &[u8])],
) -> Result<Machine, LoadError> {
    let enable_interrupt = Program::new().move_word_to_absolute(
        register::SET | register::INTERRUPT_MASTER_ENABLE | Channel::Zero.interrupt_bit(),
        register::INTERRUPT_ENABLE,
    );
    let program = start_square_wave(enable_interrupt, Channel::Zero, volume)
        .move_to_status_register(status::SUPERVISOR_INTERRUPTS_ENABLED)
        .branch_to_self();
    let handler = handler.bytes();
    let vector = HANDLER_ADDRESS.to_be_bytes();
    let mut loads: Vec<(u32, &[u8])> = vec![(HANDLER_ADDRESS, &handler), (LEVEL_4_VECTOR, &vector)];
    loads.extend_from_slice(extra);
    running_with_square_wave(&program, &loads)
}

fn render_frames(machine: &mut Machine, count: usize) -> Vec<StereoFrame> {
    let mut frames = vec![StereoFrame::default(); count];
    machine.render(&mut frames);
    frames
}

fn render_after_settling(machine: &mut Machine, count: usize) -> Vec<StereoFrame> {
    render_frames(machine, SETTLE_FRAMES);
    render_frames(machine, count)
}

fn left(frames: &[StereoFrame]) -> Vec<i16> {
    frames.iter().map(|frame| frame.left).collect()
}

/// First frame at which the beam has reached `line`.
fn frame_of_line(line: u8) -> usize {
    (f64::from(line) * FRAMES_PER_LINE) as usize
}

/// Frames from enabling a channel's DMA to its first sample byte: two words
/// fetched, one DMA slot per line, then one period (200 colour clocks).
fn dma_startup_frames() -> usize {
    (2.0 * FRAMES_PER_LINE + 2.5).ceil() as usize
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
    let mut machine = playing_square_wave(Channel::Zero, LOUD)?;
    let left = left(&render_after_settling(&mut machine, 200));

    // Sample $40 at full volume is half of one channel's range; a side
    // sums two channels, so it is a quarter of full scale (32768 / 4).
    assert_eq!(extremes(&left), Some((8192, -8192)));

    // 8 bytes x 200 colour clocks = 1600 colour clocks = 20 frames of 80.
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
        let mut machine = playing_square_wave(channel, LOUD)?;
        let frames = render_after_settling(&mut machine, 100);
        let left_active = frames.iter().any(|frame| frame.left != 0);
        let right_active = frames.iter().any(|frame| frame.right != 0);
        assert_eq!(
            (left_active, right_active),
            (on_left, !on_left),
            "{channel:?}"
        );
    }
    Ok(())
}

// Invariant: the CPU sees Paula's interrupt level, so an audio interrupt
// reaches a 68k handler. The handler halves channel 0's volume; the result
// is audible.
#[test]
fn audio_interrupt_reaches_handler() -> Result<(), LoadError> {
    let handler = Program::new()
        .move_word_to_absolute(QUIET, register::audio_volume(Channel::Zero))
        .move_word_to_absolute(Channel::Zero.interrupt_bit(), register::INTERRUPT_REQUEST)
        .return_from_exception();
    let mut machine = square_wave_with_audio_interrupt(&handler, LOUD, &[])?;
    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(extremes(&left(&frames)), Some((4096, -4096)));
    Ok(())
}

const VOLUME_ADDRESS: u32 = 0x3100;

// Invariant: each interrupt Paula raises runs the handler exactly once.
// Channel 0 interrupts once per loop of its sample; the handler toggles the
// volume between loud and quiet, so loops alternate. A handler run twice
// per interrupt would toggle back and that loop would stay loud.
#[test]
fn each_audio_interrupt_runs_handler_once() -> Result<(), LoadError> {
    // Handlers of different lengths end at different points within a CPU
    // slice; a stale interrupt level shows up only at some of them.
    for padding in 0..12 {
        let mut handler = Program::new();
        for _ in 0..padding {
            handler = handler.no_operation();
        }
        let handler = handler
            .exclusive_or_word_at_absolute(LOUD ^ QUIET, VOLUME_ADDRESS)
            .copy_word(VOLUME_ADDRESS, register::audio_volume(Channel::Zero))
            .move_word_to_absolute(Channel::Zero.interrupt_bit(), register::INTERRUPT_REQUEST)
            .return_from_exception();
        let volume = LOUD.to_be_bytes();
        let mut machine =
            square_wave_with_audio_interrupt(&handler, LOUD, &[(VOLUME_ADDRESS, &volume)])?;

        // Each positive half-cycle's peak shows that loop's volume.
        let peaks = positive_peaks(&left(&render_after_settling(&mut machine, 400)));
        assert!(peaks.len() >= 15, "padding {padding}: {peaks:?}");
        assert!(
            peaks
                .windows(2)
                .all(|pair| matches!(pair, [a, b] if a != b)),
            "padding {padding}: volume must alternate loop by loop: {peaks:?}"
        );
    }
    Ok(())
}

// Invariant: a load either fits entirely in chip RAM or writes nothing.
#[test]
fn failed_load_leaves_memory_unchanged() -> Result<(), LoadError> {
    let mut reference = playing_square_wave(Channel::Zero, LOUD)?;
    let expected = render_after_settling(&mut reference, 100);

    let mut machine = playing_square_wave(Channel::Zero, LOUD)?;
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
// harmless and read as zero; the CPU keeps running.
#[test]
fn program_touching_unmapped_memory_keeps_running() -> Result<(), LoadError> {
    let unmapped = [0xF0_0000, 0xFF_FFFC, 0xDF_F1F0, 0xFFFF_FFFE];
    let mut program = Program::new();
    for address in unmapped {
        program = program
            .move_word_to_absolute(0x1234, address)
            // Unmapped reads give zero; anything else parks the CPU silently.
            .move_word_from_absolute(address)
            .park_if_not_zero();
    }
    let program = start_square_wave(program, Channel::Zero, LOUD).branch_to_self();

    let mut machine = running_with_square_wave(&program, &[])?;
    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(extremes(&left(&frames)), Some((8192, -8192)));
    Ok(())
}

proptest! {
    // Invariant: rendering is resumable; how a stretch of frames is split
    // across calls does not change the audio.
    #[test]
    fn render_is_chunking_invariant(chunks in prop::collection::vec(1usize..64, 1..12)) {
        let fail = |error: LoadError| TestCaseError::fail(error.to_string());
        let mut whole = playing_square_wave(Channel::Zero, LOUD).map_err(fail)?;
        let expected = render_frames(&mut whole, chunks.iter().sum());

        let mut chunked = playing_square_wave(Channel::Zero, LOUD).map_err(fail)?;
        let actual: Vec<StereoFrame> = chunks
            .into_iter()
            .flat_map(|length| render_frames(&mut chunked, length))
            .collect();
        prop_assert_eq!(actual, expected);
    }
}

// `start` restarts the chipset too: nothing from the previous run plays on.
#[test]
fn restart_silences_previous_run() -> Result<(), LoadError> {
    let mut machine = playing_square_wave(Channel::Zero, LOUD)?;
    render_after_settling(&mut machine, 10);

    let idle = Program::new().branch_to_self();
    machine.load(PROGRAM_ADDRESS, &idle.bytes())?;
    machine.start(PROGRAM_ADDRESS);
    let frames = render_after_settling(&mut machine, 100);
    assert!(frames.iter().all(|frame| *frame == SILENCE));
    Ok(())
}

// Replayers time register writes by polling the beam position; it must
// advance, or such a wait never ends.
#[test]
fn beam_wait_finishes_at_the_awaited_line() -> Result<(), LoadError> {
    let program = start_square_wave(
        Program::new().wait_for_line(AWAITED_LINE),
        Channel::Zero,
        LOUD,
    )
    .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;

    let frames = render_frames(&mut machine, 1000);
    let first_sound = frames.iter().position(|frame| frame.left != 0);
    let line_reached = frame_of_line(AWAITED_LINE);
    assert!(
        first_sound.is_some_and(
            |frame| (line_reached..=line_reached + dma_startup_frames()).contains(&frame)
        ),
        "sound starts at {first_sound:?}, line reached at frame {line_reached}"
    );
    Ok(())
}

const QUIET_SQUARE_ADDRESS: u32 = 0x2100;
const QUIET_SQUARE: [u8; 8] = [0x20, 0x20, 0x20, 0x20, 0xE0, 0xE0, 0xE0, 0xE0];

// Switching a channel off and on again, however quickly, restarts it from
// its new location instead of finishing the old sample's loop.
#[test]
fn dma_off_and_on_restarts_channel_at_new_sample() -> Result<(), LoadError> {
    let program = start_square_wave(Program::new(), Channel::Zero, LOUD)
        .wait_for_line(AWAITED_LINE)
        // A new location only takes effect when the channel restarts.
        .move_long_to_absolute(
            QUIET_SQUARE_ADDRESS,
            register::audio_location(Channel::Zero),
        )
        .move_word_to_absolute(Channel::Zero.dma_bit(), register::DMA_CONTROL)
        .move_word_to_absolute(
            register::SET | register::DMA_MASTER_ENABLE | Channel::Zero.dma_bit(),
            register::DMA_CONTROL,
        )
        .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[(QUIET_SQUARE_ADDRESS, &QUIET_SQUARE)])?;

    let frames = render_frames(&mut machine, 600);
    let line_reached = frame_of_line(AWAITED_LINE);
    let first_quiet = frames
        .iter()
        .skip(line_reached)
        .position(|frame| frame.left.abs() == 4096)
        .map(|offset| line_reached + offset);
    assert!(
        first_quiet.is_some_and(|frame| frame <= line_reached + dma_startup_frames()),
        "new sample starts at {first_quiet:?}, line reached at frame {line_reached}"
    );
    Ok(())
}

// A 512 KiB Agnus drives 19 address lines, so audio DMA ignores higher
// location bits and still finds the sample.
#[test]
fn audio_dma_ignores_location_bits_beyond_chip_ram() -> Result<(), LoadError> {
    let mirrored = SAMPLE_ADDRESS | Machine::CHIP_RAM_BYTES;
    let program = start_square_wave(Program::new(), Channel::Zero, LOUD)
        .move_long_to_absolute(mirrored, register::audio_location(Channel::Zero))
        .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;
    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(extremes(&left(&frames)), Some((8192, -8192)));
    Ok(())
}

// Invariant: guest code cannot stall the host. Here the address-error
// handler sits at an odd address, so every exception raises another one,
// forever. Real hardware loops too, but each exception costs ~50 cycles, so
// emulated time still advances and `render` must return promptly.
#[test]
#[ignore = "m68k 0.18.4 charges ~0 cycles for chained address errors, so render stalls; needs an upstream fix"]
fn faulting_guest_cannot_stall_render() -> Result<(), LoadError> {
    let program = Program::new()
        .load_stack_pointer(0xFFFF_FFEA)
        .jump(PROGRAM_ADDRESS + 1);
    let odd_handler = (PROGRAM_ADDRESS + 0x179).to_be_bytes();
    let mut machine = started_machine(
        PROGRAM_ADDRESS,
        &[
            (PROGRAM_ADDRESS, &program.bytes()),
            (ADDRESS_ERROR_VECTOR, &odd_handler),
        ],
    )?;

    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        render_frames(&mut machine, 100);
        let _ = done.send(());
    });
    let outcome = finished.recv_timeout(std::time::Duration::from_secs(5));
    assert!(outcome.is_ok(), "render did not return");
    Ok(())
}
