// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Behaviour of `Machine`, observed only through its public interface.

use super::common;
use super::started_machine;

use crate::{LoadError, Machine, StereoFrame};
use common::{
    Channel, FRAMES_PER_LINE, HANDLER_ADDRESS, LOUD, POSITIVE_PULSE, PROGRAM_ADDRESS, Program,
    SAMPLE_ADDRESS, SAMPLE_LENGTH, SQUARE_WAVE, dma_startup_frames, extremes, positive_peaks,
    register, rising_edges, start_looping_sample, status,
};
use m68k::{AddressBus, CpuCore, CpuType};
use proptest::prelude::*;

const SILENCE: StereoFrame = StereoFrame { left: 0, right: 0 };

/// Frames rendered before measuring, so DMA start-up has settled.
const SETTLE_FRAMES: usize = 100;

/// Level 4 autovector: Paula raises audio interrupts on level 4.
const LEVEL_4_VECTOR: u32 = 0x70;
const ADDRESS_ERROR_VECTOR: u32 = 0x0C;

const QUIET: u16 = 32;

/// Low enough that misreading the line counter's low byte (e.g. inverted)
/// would end the wait hundreds of frames late.
const AWAITED_LINE: u8 = 0x10;

/// A machine running `program` with `SQUARE_WAVE` in chip RAM, plus `extra`.
fn running_with_square_wave(
    program: &Program,
    extra: &[(u32, &[u8])],
) -> Result<Machine, LoadError> {
    running_with_sample(program, &SQUARE_WAVE, extra)
}

/// A machine running `program` with `sample` at `SAMPLE_ADDRESS`, plus `extra`.
fn running_with_sample(
    program: &Program,
    sample: &[u8],
    extra: &[(u32, &[u8])],
) -> Result<Machine, LoadError> {
    let program = program.bytes();
    let mut loads: Vec<(u32, &[u8])> = vec![(PROGRAM_ADDRESS, &program), (SAMPLE_ADDRESS, sample)];
    loads.extend_from_slice(extra);
    started_machine(PROGRAM_ADDRESS, &loads)
}

/// A machine playing `SQUARE_WAVE` on `channel`.
fn playing_square_wave(channel: Channel, volume: u16) -> Result<Machine, LoadError> {
    let program = start_looping_sample(Program::new(), channel, volume).branch_to_self();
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
    let program = start_looping_sample(enable_interrupt, Channel::Zero, volume)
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
fn frame_of_line(line: u16) -> usize {
    (f64::from(line) * FRAMES_PER_LINE) as usize
}

/// First frame with any sound on the left side.
fn first_sound(frames: &[StereoFrame]) -> Option<usize> {
    frames.iter().position(|frame| frame.left != 0)
}

/// Whether `first` falls within the DMA start-up window after `frame`.
fn starts_within_dma_startup(first: Option<usize>, frame: usize) -> bool {
    first.is_some_and(|first| (frame..=frame + dma_startup_frames()).contains(&first))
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

// Invariant: channels 0 and 3 go left, 1 and 2 go right, each at its
// level and polarity. A positive pulse would turn negative if a side were
// inverted.
#[test]
fn channels_zero_and_three_left_one_and_two_right() -> Result<(), LoadError> {
    for channel in Channel::ALL {
        let program = start_looping_sample(Program::new(), channel, LOUD).branch_to_self();
        let mut machine = running_with_sample(&program, &POSITIVE_PULSE, &[])?;
        let frames = render_after_settling(&mut machine, 100);
        let right: Vec<i16> = frames.iter().map(|frame| frame.right).collect();
        let (active, silent) = match channel {
            Channel::Zero | Channel::Three => (left(&frames), right),
            Channel::One | Channel::Two => (right, left(&frames)),
        };
        assert_eq!(extremes(&active), Some((8192, 0)), "{channel:?}");
        assert_eq!(extremes(&silent), Some((0, 0)), "{channel:?}");
    }
    Ok(())
}

// Invariant: the CPU sees Paula's interrupt level, so an audio interrupt
// reaches a 68k handler. The handler halves channel 0's volume, so the peak
// halves.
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
    // Includes CIA space that selects no register: CIA-A's unconnected
    // register $B, and an address selecting neither chip.
    let unmapped = [
        0xF0_0000,
        0xFF_FFFC,
        0xDF_F1F0,
        0xFFFF_FFFE,
        0xBF_EB00,
        0xBF_3000,
    ];
    let mut program = Program::new();
    for address in unmapped {
        program = program
            .move_word_to_absolute(0x1234, address)
            // Unmapped reads give zero; anything else parks the CPU silently.
            .move_word_from_absolute(address)
            .park_if_not_zero();
    }
    let program = start_looping_sample(program, Channel::Zero, LOUD).branch_to_self();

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
    let program = start_looping_sample(
        Program::new().wait_for_line(AWAITED_LINE),
        Channel::Zero,
        LOUD,
    )
    .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;

    let frames = render_frames(&mut machine, 1000);
    let first_sound = frames.iter().position(|frame| frame.left != 0);
    let line_reached = frame_of_line(u16::from(AWAITED_LINE));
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

// Switching a channel off, waiting as replayers do, and on again restarts it
// from its new location instead of finishing the old sample's loop. (Paula
// only notices DMA going off at its own sample boundaries, which is why
// replayers wait in between.)
#[test]
fn dma_off_wait_on_restarts_channel_at_new_sample() -> Result<(), LoadError> {
    // Two lines (454 colour clocks) outlast one sample period (200).
    let restart_line = AWAITED_LINE + 2;
    let program = start_looping_sample(Program::new(), Channel::Zero, LOUD)
        .wait_for_line(AWAITED_LINE)
        // A new location only takes effect when the channel restarts.
        .move_long_to_absolute(
            QUIET_SQUARE_ADDRESS,
            register::audio_location(Channel::Zero),
        )
        .move_word_to_absolute(Channel::Zero.dma_bit(), register::DMA_CONTROL)
        .wait_for_line(restart_line)
        .move_word_to_absolute(
            register::SET | register::DMA_MASTER_ENABLE | Channel::Zero.dma_bit(),
            register::DMA_CONTROL,
        )
        .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[(QUIET_SQUARE_ADDRESS, &QUIET_SQUARE)])?;

    let frames = render_frames(&mut machine, 600);
    let line_reached = frame_of_line(u16::from(restart_line));
    let first_quiet = frames
        .iter()
        .skip(line_reached)
        .position(|frame| frame.left.abs() == 4096)
        .map(|offset| line_reached + offset);
    assert!(
        first_quiet.is_some_and(|frame| frame <= line_reached + dma_startup_frames()),
        "new sample starts at {first_quiet:?}, restarted at frame {line_reached}"
    );
    Ok(())
}

// A 512 KiB Agnus drives 19 address lines, so audio DMA ignores higher
// location bits and still finds the sample.
#[test]
fn audio_dma_ignores_location_bits_beyond_chip_ram() -> Result<(), LoadError> {
    let mirrored = SAMPLE_ADDRESS | Machine::CHIP_RAM_BYTES;
    let program = start_looping_sample(Program::new(), Channel::Zero, LOUD)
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

const TRAP_0_VECTOR: u32 = 0x80;

/// Flat memory for a reference CPU outside any `Machine`.
struct FlatMemory(Vec<u8>);

impl AddressBus for FlatMemory {
    fn read_byte(&mut self, address: u32) -> u8 {
        self.0.get(address as usize).copied().unwrap_or(0)
    }
    fn read_word(&mut self, address: u32) -> u16 {
        u16::from_be_bytes([self.read_byte(address), self.read_byte(address + 1)])
    }
    fn read_long(&mut self, address: u32) -> u32 {
        u32::from(self.read_word(address)) << 16 | u32::from(self.read_word(address + 2))
    }
    fn write_byte(&mut self, address: u32, value: u8) {
        if let Some(byte) = self.0.get_mut(address as usize) {
            *byte = value;
        }
    }
    fn write_word(&mut self, address: u32, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.write_byte(address, high);
        self.write_byte(address + 1, low);
    }
    fn write_long(&mut self, address: u32, value: u32) {
        self.write_word(address, (value >> 16) as u16);
        self.write_word(address + 2, value as u16);
    }
}

/// CPU cycles the m68k core itself charges to run from `PROGRAM_ADDRESS`
/// to `until`, set up as `Machine::start` documents. `execute` takes traps
/// itself, so nothing of `Machine`'s own clocking is involved.
fn reference_cycles(loads: &[(u32, &[u8])], until: u32) -> i64 {
    let mut memory = FlatMemory(vec![0; Machine::CHIP_RAM_BYTES as usize]);
    for (start, bytes) in loads {
        for (address, byte) in (*start..).zip(bytes.iter()) {
            memory.write_byte(address, *byte);
        }
    }
    let mut cpu = CpuCore::new();
    cpu.set_cpu_type(CpuType::M68020);
    cpu.pulse_reset();
    cpu.set_sr(0x2700);
    cpu.set_sp(Machine::CHIP_RAM_BYTES);
    cpu.pc = PROGRAM_ADDRESS;
    let mut cycles = 0;
    while cpu.pc != until {
        cycles += i64::from(cpu.execute(&mut memory, 1));
        assert!(
            cycles < 10_000_000,
            "reference CPU never reached ${until:X}"
        );
    }
    cycles
}

// Invariant: the CPU gets exactly two cycles per colour clock, trap
// exceptions included. A delay loop of known cost delays the tone by
// exactly that many colour clocks.
#[test]
fn cpu_runs_two_cycles_per_colour_clock() -> Result<(), LoadError> {
    let delay = Program::new().count_down_through_trap(1000);
    let tone_starts_at = PROGRAM_ADDRESS + delay.bytes().len() as u32;
    let program = start_looping_sample(delay, Channel::Zero, LOUD).branch_to_self();
    let handler = Program::new().return_from_exception().bytes();
    let vector = HANDLER_ADDRESS.to_be_bytes();
    let program_bytes = program.bytes();
    let loads: [(u32, &[u8]); 4] = [
        (PROGRAM_ADDRESS, &program_bytes),
        (SAMPLE_ADDRESS, &SQUARE_WAVE),
        (HANDLER_ADDRESS, &handler),
        (TRAP_0_VECTOR, &vector),
    ];
    let delay_cycles = reference_cycles(&loads, tone_starts_at);
    // Two CPU cycles per colour clock, 80 colour clocks per frame.
    let delay_frames = usize::try_from(delay_cycles / 160).unwrap();
    assert!(
        delay_frames > 100,
        "delay too short to measure: {delay_frames}"
    );

    let mut machine = started_machine(PROGRAM_ADDRESS, &loads)?;
    let first = first_sound(&render_frames(&mut machine, delay_frames + 50));
    assert!(
        starts_within_dma_startup(first, delay_frames),
        "sound starts at {first:?}, delay ends at frame {delay_frames}"
    );
    Ok(())
}

// Each register the guest reads back reports what was written, with
// set/clear writes applied bit by bit and DMA status bits kept out. The
// program parks (silently) at the first mismatch.
#[test]
fn custom_registers_read_back_what_was_written() -> Result<(), LoadError> {
    use register::*;
    let audio_one = Channel::One.interrupt_bit();
    let modulation = MODULATE_VOLUME_0_TO_1 | MODULATE_PERIOD_0_TO_1;
    let three = Channel::Three.dma_bit();
    let checks = Program::new()
        .move_word_to_absolute(SET | BLITTER_BUSY | BLITTER_PRIORITY | three, DMA_CONTROL)
        .park_unless_word_equals(BLITTER_PRIORITY | three, DMA_CONTROL_READ)
        .move_word_to_absolute(BLITTER_PRIORITY, DMA_CONTROL)
        .park_unless_word_equals(three, DMA_CONTROL_READ)
        .move_word_to_absolute(three, DMA_CONTROL)
        .park_unless_word_equals(0, DMA_CONTROL_READ)
        .move_word_to_absolute(SET | INTERRUPT_MASTER_ENABLE | audio_one, INTERRUPT_ENABLE)
        .park_unless_word_equals(INTERRUPT_MASTER_ENABLE | audio_one, INTERRUPT_ENABLE_READ)
        .move_word_to_absolute(INTERRUPT_MASTER_ENABLE | audio_one, INTERRUPT_ENABLE)
        .park_unless_word_equals(0, INTERRUPT_ENABLE_READ)
        .move_word_to_absolute(SET | audio_one, INTERRUPT_REQUEST)
        .park_unless_word_equals(audio_one, INTERRUPT_REQUEST_READ)
        .move_word_to_absolute(audio_one, INTERRUPT_REQUEST)
        .park_unless_word_equals(0, INTERRUPT_REQUEST_READ)
        .move_word_to_absolute(SET | modulation, AUDIO_CONTROL)
        .park_unless_word_equals(modulation, AUDIO_CONTROL_READ)
        .move_word_to_absolute(modulation, AUDIO_CONTROL)
        .park_unless_word_equals(0, AUDIO_CONTROL_READ);
    let program = start_looping_sample(checks, Channel::Zero, LOUD).branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;
    let frames = render_after_settling(&mut machine, 100);
    assert_eq!(extremes(&left(&frames)), Some((8192, -8192)));
    Ok(())
}

// The line counter has nine bits; its top bit is read separately.
#[test]
fn beam_wait_reaches_lines_past_255() -> Result<(), LoadError> {
    let program = Program::new().wait_until_word_equals(1, register::BEAM_POSITION_HIGH);
    let program = start_looping_sample(program, Channel::Zero, LOUD).branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;
    let line_256 = frame_of_line(256);
    let first = first_sound(&render_frames(&mut machine, line_256 + 50));
    assert!(
        starts_within_dma_startup(first, line_256),
        "sound starts at {first:?}, line 256 reached at frame {line_256}"
    );
    Ok(())
}

// Clearing one channel's DMA bit stops that channel and leaves the others
// playing.
#[test]
fn switching_one_channel_off_leaves_the_others_playing() -> Result<(), LoadError> {
    let both = start_looping_sample(Program::new(), Channel::Zero, LOUD);
    let program = start_looping_sample(both, Channel::One, LOUD)
        .wait_for_line(AWAITED_LINE)
        .move_word_to_absolute(Channel::One.dma_bit(), register::DMA_CONTROL)
        .branch_to_self();
    let mut machine = running_with_square_wave(&program, &[])?;
    let frames = render_frames(&mut machine, 400);

    // Allow one full sample loop (20 frames) for the channel to wind down.
    let settled = &frames[frame_of_line(u16::from(AWAITED_LINE)) + 25..];
    let right: Vec<i16> = settled.iter().map(|frame| frame.right).collect();
    assert!(
        right.windows(2).all(|pair| pair[0] == pair[1]),
        "channel 1 still playing: {:?}",
        &right[..40]
    );
    assert_eq!(extremes(&left(settled)), Some((8192, -8192)));
    Ok(())
}

// UAE's audio.c zeroes a channel that goes idle. The sample never reaches
// zero, so only the stop can silence it.
#[test]
fn stopped_channel_falls_silent() -> Result<(), LoadError> {
    const STOP_LINE: u8 = 100;
    /// Paula plays out the word it has: four sample periods at most.
    const PLAY_OUT_FRAMES: usize = 20;
    for channel in Channel::ALL {
        let program = start_looping_sample(Program::new(), channel, LOUD)
            .wait_for_line(STOP_LINE)
            .move_word_to_absolute(channel.dma_bit(), register::DMA_CONTROL)
            .branch_to_self();
        let mut machine = running_with_sample(&program, &[0x40; SAMPLE_LENGTH], &[])?;
        let before = render_frames(&mut machine, frame_of_line(STOP_LINE.into()));
        render_frames(&mut machine, PLAY_OUT_FRAMES);
        let after = render_frames(&mut machine, 100);
        let heard = |frame: &StereoFrame| i32::from(frame.left) + i32::from(frame.right);
        assert_eq!(before.last().map(heard), Some(8192), "{channel:?}");
        assert!(after.iter().all(|frame| *frame == SILENCE), "{channel:?}");
    }
    Ok(())
}
