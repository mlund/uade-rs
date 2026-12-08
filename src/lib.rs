//! A minimal Amiga for replaying music: a 68020 driving Paula over chip RAM.
//!
//! [`Machine`] is the whole interface. Load code and samples into chip RAM,
//! start the CPU, then pull audio with [`Machine::render`]. The CPU core and
//! Paula emulation are implementation details and never appear here.

mod board;

use board::{Board, CHIP_RAM_SIZE};
use m68k::{CpuCore, CpuType};

/// Colour clocks per output frame. With the PAL colour clock of
/// 3 546 895 Hz this gives about 44 336 frames per second.
pub const COLOUR_CLOCKS_PER_FRAME: u32 = 80;

/// The CPU runs at twice the colour clock (7.09 MHz on PAL).
const CPU_CYCLES_PER_COLOUR_CLOCK: i32 = 2;

/// Colour clocks the CPU runs ahead of the chipset in one go. Smaller means
/// lower interrupt latency and more per-call overhead.
const COLOUR_CLOCKS_PER_SLICE: u32 = 8;

/// Generous bound on one 68020 instruction plus exception entry, in cycles.
const MAX_INSTRUCTION_CYCLES: i32 = 1024;

/// Status register at start: supervisor mode, all interrupts masked.
const SUPERVISOR_INTERRUPTS_MASKED: u16 = 0x2700;

/// One stereo output sample. `repr(C)` so a slice can be handed to host
/// audio buffers (e.g. Web Audio) as interleaved left/right `i16`.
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
                "{length} bytes at ${address:06X} do not fit in {CHIP_RAM_SIZE} bytes of chip RAM"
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
/// - Every frame is exactly [`COLOUR_CLOCKS_PER_FRAME`] colour clocks, so
///   rendering in one call or many gives the same audio.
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
        if self.board.load(address, bytes) {
            Ok(())
        } else {
            Err(LoadError::OutOfRange {
                address,
                length: bytes.len(),
            })
        }
    }

    /// Start (or restart) the CPU at `entry` in supervisor mode with all
    /// interrupts masked and the stack at the top of chip RAM.
    pub fn start(&mut self, entry: u32) {
        self.cpu.pulse_reset();
        self.cpu.set_sr(SUPERVISOR_INTERRUPTS_MASKED);
        self.cpu.set_sp(CHIP_RAM_SIZE as u32);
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
            for _ in 0..COLOUR_CLOCKS_PER_SLICE {
                self.board.advance_colour_clock();
                let (slice_left, slice_right) = self.board.output();
                left += slice_left;
                right += slice_right;
            }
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
        self.cpu.set_irq(self.board.interrupt_level());
        let budget = colour_clocks as i32 * CPU_CYCLES_PER_COLOUR_CLOCK - self.cpu_cycle_debt;
        if budget <= 0 {
            self.cpu_cycle_debt = -budget;
            return;
        }
        let spent = self.cpu.execute(&mut self.board, budget);
        self.cpu_cycle_debt = (spent - budget).max(0);
        // Overshoot is at most one instruction or exception; anything larger
        // means cycles are being invented and audio timing would drift.
        debug_assert!(
            self.cpu_cycle_debt <= MAX_INSTRUCTION_CYCLES,
            "{}",
            self.cpu_cycle_debt
        );
    }
}

/// Full scale ±1.0 to `i16`; `as` saturates, so out-of-range input clips.
fn to_sample(level: f32) -> i16 {
    (level * 32768.0).round() as i16
}
