// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! A minimal Amiga for replaying music: a 68020 driving Paula over chip RAM,
//! timed by the vertical blank and the two CIAs' timers.
//!
//! [`Song`] plays a module with one of UADE's eagleplayers, booted by
//! UADE's score; [`PlayerCatalog`] picks the player from eagleplayer.conf.
//! The machine underneath, its CPU core and Paula emulation are
//! implementation details and never appear here.
//!
//! [`SCORE`] is built in. UADE's players are in [`players`], with the
//! `players` feature (the default), or in any UADE installation. The `lha`
//! feature unpacks Amiga archives in memory; `cli` builds the `uade-rs`
//! command.

#![deny(missing_docs)]

mod board;
mod bytes;
mod channels;
mod detect;
mod info;
#[cfg(feature = "lha")]
pub mod lha;
mod output;
#[cfg(feature = "players")]
pub mod players;
mod song;
#[cfg(test)]
mod tests;

pub use channels::{ChannelFrame, ChannelState};
pub use detect::{DetectedBy, Detection, NotDetected, Player, PlayerCatalog};
pub use info::{ModuleInfo, Sample, SampleDetails};
pub use output::{Filter, Panning};

use board::{Board, GuestMemory};
use m68k::{CpuCore, CpuType, CycleBatchControl, CycleBatchExit};
use output::OutputStage;
pub use song::{
    BootError, CompanionFiles, CompanionPath, EndReason, Rendered, Song, SongFiles, SongInfo,
    SongOptions, Status, SubsongRange,
};

/// UADE's score, the 68k program that boots a player and relays between it
/// and the host, for [`SongFiles::score`]. Licensed under the GNU LGPL.
pub const SCORE: &[u8] = include_bytes!("../amigasrc/score/score");

/// PAL colour clock: Paula's and Agnus's time base.
const PAL_COLOUR_CLOCK_HZ: f64 = 3_546_895.0;

/// Colour clocks averaged into one output frame.
const COLOUR_CLOCKS_PER_FRAME: u32 = 80;

/// Output frames per second (PAL): 3 546 895 Hz / 80 ≈ 44 336.19.
pub const FRAMES_PER_SECOND: f64 = PAL_COLOUR_CLOCK_HZ / COLOUR_CLOCKS_PER_FRAME as f64;

/// The CPU runs at twice the colour clock (7.09 MHz on PAL).
const CPU_CYCLES_PER_COLOUR_CLOCK: i32 = 2;

/// Colour clocks the CPU runs ahead of the chipset in one go. Smaller means
/// lower interrupt latency and more per-call overhead.
const COLOUR_CLOCKS_PER_SLICE: u32 = 8;
const _: () = assert!(COLOUR_CLOCKS_PER_FRAME.is_multiple_of(COLOUR_CLOCKS_PER_SLICE));

/// Generous bound on one 68020 instruction plus exception entry, in cycles.
const MAX_INSTRUCTION_CYCLES: i32 = 1024;

/// Status register at start: supervisor mode, all interrupts masked.
const SUPERVISOR_INTERRUPTS_MASKED: u16 = 0x2700;

/// One stereo output sample at [`FRAMES_PER_SECOND`]. `repr(C)` so
/// a slice can be handed to host audio buffers (e.g. Web Audio) as
/// interleaved left/right `i16`.
///
/// Gain: each side sums two channels, so one channel at full volume playing
/// its largest sample reaches half of full scale; sample `$40` reaches a
/// quarter (±8192). Each frame is the average of the output over its
/// colour clocks; a [`Song`] then applies its [`Filter`] and [`Panning`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StereoFrame {
    /// Left output.
    pub left: i16,
    /// Right output.
    pub right: i16,
}

/// Why [`Machine::load`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoadError {
    /// Some of `length` bytes from `address` fall outside chip RAM.
    OutOfRange {
        /// First byte the load would write.
        address: u32,
        /// Number of bytes.
        length: usize,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfRange { address, length } => write!(
                formatter,
                "{length} bytes at ${address:06X} do not fit in {} bytes of chip RAM",
                Machine::CHIP_RAM_BYTES
            ),
        }
    }
}

impl std::error::Error for LoadError {}

/// The emulated machine.
///
/// Invariants callers can rely on:
/// - Guest code cannot make the host fail: unmapped reads give zero and
///   unmapped writes are ignored.
/// - Every frame covers the same span of emulated time, so rendering in one
///   call or many gives the same audio.
/// - The CPU sees a change of interrupt level at most 8 colour clocks
///   (about 2.3 µs) late.
pub(crate) struct Machine {
    cpu: CpuCore,
    board: Board,
    running: bool,
    /// CPU cycles already spent beyond the last slice's budget; an
    /// instruction cannot stop mid-way, so the next slice pays it back.
    cpu_cycle_debt: i32,
    output: OutputStage,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    /// Chip RAM size: 8 MiB at address 0, as UADE configures its Amiga
    /// (players and modules are loaded there, with no fast RAM).
    pub(crate) const CHIP_RAM_BYTES: u32 = 8 * 1024 * 1024;

    /// A machine with blank chip RAM and the CPU not yet started.
    #[must_use]
    pub(crate) fn new() -> Self {
        let mut cpu = CpuCore::new();
        cpu.set_cpu_type(CpuType::M68020);
        Self {
            cpu,
            board: Board::new(),
            running: false,
            cpu_cycle_debt: 0,
            output: OutputStage::raw(),
        }
    }

    /// Copy `bytes` into chip RAM at `address`.
    ///
    /// # Errors
    ///
    /// [`LoadError::OutOfRange`] if any byte would fall outside chip RAM; in
    /// that case nothing is written.
    #[cfg(test)]
    pub(crate) fn load(&mut self, address: u32, bytes: &[u8]) -> Result<(), LoadError> {
        self.board.load(address, bytes)
    }

    /// Start (or restart) at `entry`. Chip RAM is kept; the CPU and chipset
    /// restart from power-on state, so nothing from a previous run plays on.
    ///
    /// The CPU begins in supervisor mode with all interrupts masked. Its
    /// exception vectors are read from chip RAM at `$000..$400`, and its
    /// stack grows down from the top of chip RAM, so keep that end free.
    pub(crate) fn start(&mut self, entry: u32) {
        self.board.reset_chipset();
        self.cpu.pulse_reset();
        self.cpu.set_sr(SUPERVISOR_INTERRUPTS_MASKED);
        self.cpu.set_sp(Self::CHIP_RAM_BYTES);
        self.cpu.pc = entry;
        self.cpu_cycle_debt = 0;
        self.running = true;
    }

    /// Fill `frames` with the next stretch of audio. Silent until
    /// [`start`](Self::start) has been called.
    #[cfg(test)]
    pub(crate) fn render(&mut self, frames: &mut [StereoFrame]) {
        for frame in frames {
            *frame = self.render_frame(&mut ()).0;
        }
    }

    /// Sets the filter and panning for all later output. A bare machine gives
    /// Paula's raw output.
    pub(crate) fn set_output(&mut self, filter: Filter, panning: Panning) {
        self.output = OutputStage::new(filter, panning);
    }

    /// Paula's channels as they play now.
    pub(crate) fn channel_states(&self) -> [ChannelState; 4] {
        self.board.channel_states()
    }

    /// Chip RAM, for a host setting up or answering the guest.
    pub(crate) fn memory(&mut self) -> GuestMemory<'_> {
        GuestMemory::new(&mut self.board)
    }

    /// The next frame, with `host` answering the guest's `TRAP`s, and each
    /// channel's share of it.
    pub(crate) fn render_frame(&mut self, host: &mut impl Host) -> (StereoFrame, ChannelFrame) {
        let mut levels = [0.0_f32; 4];
        for _ in 0..COLOUR_CLOCKS_PER_FRAME / COLOUR_CLOCKS_PER_SLICE {
            self.run_cpu(COLOUR_CLOCKS_PER_SLICE, host);
            self.board.run(COLOUR_CLOCKS_PER_SLICE, &mut levels);
        }
        let average = COLOUR_CLOCKS_PER_FRAME as f32;
        // Each side summed before averaging, as one rounding.
        let [zero, one, two, three] = levels;
        let (left, right) = self.output.process(
            (zero + three) / average,
            (one + two) / average,
            self.board.led_filter_on(),
        );
        let channels = ChannelFrame {
            levels: levels.map(|level| level / average),
        };
        let frame = StereoFrame {
            left: to_sample(left),
            right: to_sample(right),
        };
        (frame, channels)
    }

    fn run_cpu(&mut self, colour_clocks: u32, host: &mut impl Host) {
        if !self.running {
            return;
        }
        let mut remaining =
            colour_clocks as i32 * CPU_CYCLES_PER_COLOUR_CLOCK - self.cpu_cycle_debt;
        while remaining > 0 {
            // The core treats the level as a latch it clears on taking an
            // interrupt, so refresh it from Paula before every batch and
            // after every instruction or interrupt entry, as the wires would.
            self.cpu.set_irq(self.board.interrupt_level());
            let batch = self.cpu.run_for_cycles_with_boundary_hook(
                &mut self.board,
                remaining,
                |cpu, board, _| {
                    cpu.set_irq(board.interrupt_level());
                    CycleBatchControl::Continue
                },
            );
            let spent = batch.cycles + self.finish_batch(batch.exit, remaining, host);
            if spent <= 0 {
                break;
            }
            remaining -= spent;
        }
        self.cpu_cycle_debt = (-remaining).max(0);
        // Overshoot is at most one instruction or exception; anything larger
        // means cycles are being invented and audio timing would drift.
        debug_assert!(
            self.cpu_cycle_debt <= MAX_INSTRUCTION_CYCLES,
            "{}",
            self.cpu_cycle_debt
        );
    }

    /// Extra cycles spent handling why a batch stopped. Trapping
    /// instructions are taken as ordinary exceptions through the guest's
    /// vectors, after the host has seen `TRAP`s (so its replies are in
    /// memory when the handler runs); a stopped CPU idles for the rest of
    /// the slice.
    fn finish_batch(&mut self, exit: CycleBatchExit, remaining: i32, host: &mut impl Host) -> i32 {
        let bus = &mut self.board;
        match exit {
            CycleBatchExit::BudgetExhausted | CycleBatchExit::BoundaryRequested => 0,
            CycleBatchExit::Stopped => remaining,
            CycleBatchExit::AlineTrap { .. } => self.cpu.take_aline_exception(bus),
            CycleBatchExit::FlineTrap { .. } => self.cpu.take_fline_exception(bus),
            CycleBatchExit::TrapInstruction { trap_num } => {
                host.trap(trap_num, &mut GuestMemory::new(bus));
                self.cpu.take_trap_exception(bus, trap_num)
            }
            CycleBatchExit::Breakpoint { .. } => self.cpu.take_bkpt_exception(bus),
            CycleBatchExit::IllegalInstruction { .. } => self.cpu.take_illegal_exception(bus),
        }
    }
}

/// What answers the guest's `TRAP` calls.
pub(crate) trait Host {
    /// The guest executed `TRAP #number`; called before the exception is
    /// taken, as UADE does for score's messages.
    fn trap(&mut self, number: u8, memory: &mut GuestMemory<'_>);
}

/// A bare machine: traps go to the guest's own vectors only.
impl Host for () {
    fn trap(&mut self, _number: u8, _memory: &mut GuestMemory<'_>) {}
}

/// The `i16` magnitude of a full-scale (±1.0) level: 2^15, not
/// `i16::MAX`, so Paula's levels (8-bit samples times 6-bit volumes, exact
/// binary fractions) land on exact integers. +1.0 itself clips to
/// `i16::MAX`.
const FULL_SCALE: f32 = -(i16::MIN as f32);

/// Full scale ±1.0 to `i16`; `as` saturates, so out-of-range input clips.
fn to_sample(level: f32) -> i16 {
    (level * FULL_SCALE).round() as i16
}
