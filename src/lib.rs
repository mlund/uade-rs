//! A minimal Amiga for replaying music: a 68020 driving Paula over chip RAM,
//! timed by the vertical blank and the two CIAs' timers.
//!
//! [`Machine`] is the whole interface. Load code and samples into chip RAM,
//! start the CPU, then pull audio with [`Machine::render`]. The CPU core and
//! Paula emulation are implementation details and never appear here.

mod board;

use board::Board;
use m68k::{CpuCore, CpuType, CycleBatchControl, CycleBatchExit};

/// PAL colour clock: Paula's and Agnus's time base.
const PAL_COLOUR_CLOCK_HZ: f64 = 3_546_895.0;

/// Colour clocks averaged into one output frame.
const COLOUR_CLOCKS_PER_FRAME: u32 = 80;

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

/// One stereo output sample at [`Machine::FRAMES_PER_SECOND`]. `repr(C)` so
/// a slice can be handed to host audio buffers (e.g. Web Audio) as
/// interleaved left/right `i16`.
///
/// Gain: each side sums two channels, so one channel at full volume playing
/// its largest sample reaches half of full scale; sample `$40` reaches a
/// quarter (±8192). Each frame is the average of the output over its
/// colour clocks; there is no filtering beyond that.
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
pub enum LoadError {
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
pub struct Machine {
    cpu: CpuCore,
    board: Board,
    running: bool,
    /// CPU cycles already spent beyond the last slice's budget; an
    /// instruction cannot stop mid-way, so the next slice pays it back.
    cpu_cycle_debt: i32,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    /// Output frames per second (PAL): 3 546 895 Hz / 80 ≈ 44 336.19.
    pub const FRAMES_PER_SECOND: f64 = PAL_COLOUR_CLOCK_HZ / COLOUR_CLOCKS_PER_FRAME as f64;

    /// Chip RAM size: 512 KiB at address 0, as on an A500.
    pub const CHIP_RAM_BYTES: u32 = 512 * 1024;

    /// A machine with blank chip RAM and the CPU not yet started.
    #[must_use]
    pub fn new() -> Self {
        let mut cpu = CpuCore::new();
        cpu.set_cpu_type(CpuType::M68020);
        Self {
            cpu,
            board: Board::new(),
            running: false,
            cpu_cycle_debt: 0,
        }
    }

    /// Copy `bytes` into chip RAM at `address`.
    ///
    /// # Errors
    ///
    /// [`LoadError::OutOfRange`] if any byte would fall outside chip RAM; in
    /// that case nothing is written.
    pub fn load(&mut self, address: u32, bytes: &[u8]) -> Result<(), LoadError> {
        self.board.load(address, bytes)
    }

    /// Start (or restart) at `entry`. Chip RAM is kept; the CPU and chipset
    /// restart from power-on state, so nothing from a previous run plays on.
    ///
    /// The CPU begins in supervisor mode with all interrupts masked. Its
    /// exception vectors are read from chip RAM at `$000..$400`, and its
    /// stack grows down from the top of chip RAM, so keep that end free.
    pub fn start(&mut self, entry: u32) {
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
    pub fn render(&mut self, frames: &mut [StereoFrame]) {
        for frame in frames {
            *frame = self.render_frame();
        }
    }

    fn render_frame(&mut self) -> StereoFrame {
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        for _ in 0..COLOUR_CLOCKS_PER_FRAME / COLOUR_CLOCKS_PER_SLICE {
            self.run_cpu(COLOUR_CLOCKS_PER_SLICE);
            let slice = self.board.run(COLOUR_CLOCKS_PER_SLICE);
            left += slice.left;
            right += slice.right;
        }
        let average = COLOUR_CLOCKS_PER_FRAME as f32;
        StereoFrame {
            left: to_sample(left / average),
            right: to_sample(right / average),
        }
    }

    fn run_cpu(&mut self, colour_clocks: u32) {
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
            let spent = batch.cycles + self.finish_batch(batch.exit, remaining);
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
    /// vectors; a stopped CPU idles for the rest of the slice.
    fn finish_batch(&mut self, exit: CycleBatchExit, remaining: i32) -> i32 {
        let bus = &mut self.board;
        match exit {
            CycleBatchExit::BudgetExhausted | CycleBatchExit::BoundaryRequested => 0,
            CycleBatchExit::Stopped => remaining,
            CycleBatchExit::AlineTrap { .. } => self.cpu.take_aline_exception(bus),
            CycleBatchExit::FlineTrap { .. } => self.cpu.take_fline_exception(bus),
            CycleBatchExit::TrapInstruction { trap_num } => {
                self.cpu.take_trap_exception(bus, trap_num)
            }
            CycleBatchExit::Breakpoint { .. } => self.cpu.take_bkpt_exception(bus),
            CycleBatchExit::IllegalInstruction { .. } => self.cpu.take_illegal_exception(bus),
        }
    }
}

/// Full scale ±1.0 to `i16`; `as` saturates, so out-of-range input clips.
fn to_sample(level: f32) -> i16 {
    (level * 32768.0).round() as i16
}
