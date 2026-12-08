// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Test-only 68000 program builder. No assembler is installed, so test
//! programs are encoded by hand; each method appends one instruction or a
//! fixed sequence.

/// One of Paula's four audio channels, as a guest program addresses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Channel {
    Zero,
    One,
    Two,
    Three,
}

impl Channel {
    pub(crate) const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    fn number(self) -> u16 {
        self as u16
    }

    /// This channel's bit in DMA control and in the interrupt registers.
    pub(crate) fn dma_bit(self) -> u16 {
        1 << self.number()
    }

    pub(crate) fn interrupt_bit(self) -> u16 {
        1 << (7 + self.number())
    }
}

/// Custom-chip register addresses and bits: the guest-facing interface.
pub(crate) mod register {
    use super::Channel;

    pub(crate) const DMA_CONTROL: u32 = 0xDF_F096;
    pub(crate) const DMA_CONTROL_READ: u32 = 0xDF_F002;
    /// Beam position, high word: bit 0 is the line counter's bit 8.
    pub(crate) const BEAM_POSITION_HIGH: u32 = 0xDF_F004;
    /// Beam position: line counter (low 8 bits) in the high byte,
    /// horizontal position in the low byte.
    pub(crate) const BEAM_POSITION: u32 = 0xDF_F006;
    pub(crate) const INTERRUPT_ENABLE: u32 = 0xDF_F09A;
    pub(crate) const INTERRUPT_ENABLE_READ: u32 = 0xDF_F01C;
    pub(crate) const INTERRUPT_REQUEST: u32 = 0xDF_F09C;
    pub(crate) const INTERRUPT_REQUEST_READ: u32 = 0xDF_F01E;
    pub(crate) const AUDIO_CONTROL: u32 = 0xDF_F09E;
    pub(crate) const AUDIO_CONTROL_READ: u32 = 0xDF_F010;

    /// Interrupt bit for vertical blank (level 3).
    pub(crate) const VERTICAL_BLANK: u16 = 1 << 5;
    /// Interrupt bit CIA-A raises (level 2).
    pub(crate) const PORTS: u16 = 1 << 3;
    /// Interrupt bit CIA-B raises (level 6).
    pub(crate) const EXTERNAL: u16 = 1 << 13;

    /// Set bit 15 of a write to set the 1-bits written; clear it to clear them.
    pub(crate) const SET: u16 = 0x8000;
    /// DMA control: master enable for all DMA.
    pub(crate) const DMA_MASTER_ENABLE: u16 = 1 << 9;
    /// DMA control: the blitter may take CPU bus cycles (writable).
    pub(crate) const BLITTER_PRIORITY: u16 = 1 << 10;
    /// DMA control: blitter busy, a status bit no write can set.
    pub(crate) const BLITTER_BUSY: u16 = 1 << 14;
    /// Interrupt enable: master enable for all interrupts.
    pub(crate) const INTERRUPT_MASTER_ENABLE: u16 = 1 << 14;
    /// Audio control: channel 0 modulates channel 1's volume.
    pub(crate) const MODULATE_VOLUME_0_TO_1: u16 = 1 << 0;
    /// Audio control: channel 0 modulates channel 1's period.
    pub(crate) const MODULATE_PERIOD_0_TO_1: u16 = 1 << 4;

    /// The first of a channel's registers: where its sample starts.
    pub(crate) fn audio_location(channel: Channel) -> u32 {
        0xDF_F0A0 + 0x10 * u32::from(channel.number())
    }
    pub(crate) fn audio_length(channel: Channel) -> u32 {
        audio_location(channel) + 4
    }
    pub(crate) fn audio_period(channel: Channel) -> u32 {
        audio_location(channel) + 6
    }
    pub(crate) fn audio_volume(channel: Channel) -> u32 {
        audio_location(channel) + 8
    }
}

/// One of the two 8520 CIAs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cia {
    /// On odd addresses from `$BFE001`; interrupts on level 2.
    A,
    /// On even addresses from `$BFD000`; interrupts on level 6.
    B,
}

/// A CIA register, numbered as the chip numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CiaRegister {
    PortA = 0x0,
    PortB = 0x1,
    PortADirection = 0x2,
    PortBDirection = 0x3,
    TimerALow = 0x4,
    TimerAHigh = 0x5,
    TimerBLow = 0x6,
    TimerBHigh = 0x7,
    TimeOfDayLow = 0x8,
    TimeOfDayMiddle = 0x9,
    TimeOfDayHigh = 0xA,
    SerialData = 0xC,
    InterruptControl = 0xD,
    ControlA = 0xE,
    ControlB = 0xF,
}

/// One of a CIA's two timers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Timer {
    A,
    B,
}

impl Timer {
    /// The timer's control register.
    pub(crate) fn control(self) -> CiaRegister {
        match self {
            Self::A => CiaRegister::ControlA,
            Self::B => CiaRegister::ControlB,
        }
    }

    /// The timer's underflow bit in the interrupt control register.
    pub(crate) fn underflow_event(self) -> u8 {
        match self {
            Self::A => cia::TIMER_A,
            Self::B => cia::TIMER_B,
        }
    }

    pub(crate) fn latch_low(self) -> CiaRegister {
        match self {
            Self::A => CiaRegister::TimerALow,
            Self::B => CiaRegister::TimerBLow,
        }
    }

    pub(crate) fn latch_high(self) -> CiaRegister {
        match self {
            Self::A => CiaRegister::TimerAHigh,
            Self::B => CiaRegister::TimerBHigh,
        }
    }
}

impl Cia {
    /// Where `register` of this CIA sits: one register per 256 bytes.
    pub(crate) fn address(self, register: CiaRegister) -> u32 {
        let base = match self {
            Self::A => 0xBF_E001,
            Self::B => 0xBF_D000,
        };
        base + 0x100 * register as u32
    }

    /// The interrupt request bit this CIA raises.
    pub(crate) fn interrupt_bit(self) -> u16 {
        match self {
            Self::A => register::PORTS,
            Self::B => register::EXTERNAL,
        }
    }

    /// The autovector for this CIA's interrupt level.
    pub(crate) fn vector(self) -> u32 {
        match self {
            Self::A => 0x68,
            Self::B => 0x78,
        }
    }
}

/// CIA control and interrupt-control bits.
pub(crate) mod cia {
    /// Control: the timer counts.
    pub(crate) const START: u8 = 0x01;
    /// Control: stop after one underflow.
    pub(crate) const ONE_SHOT: u8 = 0x08;
    /// Control: copy the latch into the counter now.
    pub(crate) const FORCE_LOAD: u8 = 0x10;
    /// Control B: count timer A underflows instead of E-clocks.
    pub(crate) const COUNT_TIMER_A_UNDERFLOWS: u8 = 0x40;
    /// Interrupt control: timer A underflow.
    pub(crate) const TIMER_A: u8 = 0x01;
    /// Interrupt control: timer B underflow.
    pub(crate) const TIMER_B: u8 = 0x02;
    /// Interrupt control: time-of-day alarm.
    pub(crate) const ALARM: u8 = 0x04;
    /// Control B: time-of-day writes set the alarm, not the counter.
    pub(crate) const WRITE_ALARM: u8 = 0x80;
    /// Interrupt control write: set (rather than clear) the given mask bits.
    pub(crate) const SET: u8 = 0x80;
}

/// 68000 status register values.
pub(crate) mod status {
    /// Supervisor mode, interrupt mask 0: every level is taken.
    pub(crate) const SUPERVISOR_INTERRUPTS_ENABLED: u16 = 0x2000;
}

/// Big-endian 68000 machine code under construction.
#[derive(Default)]
pub(crate) struct Program {
    words: Vec<u16>,
}

impl Program {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn long(mut self, value: u32) -> Self {
        let [high_0, high_1, low_0, low_1] = value.to_be_bytes();
        self.words.push(u16::from_be_bytes([high_0, high_1]));
        self.words.push(u16::from_be_bytes([low_0, low_1]));
        self
    }

    fn word(mut self, value: u16) -> Self {
        self.words.push(value);
        self
    }

    /// `self` followed by `next`.
    pub(crate) fn then(mut self, next: Self) -> Self {
        self.words.extend(next.words);
        self
    }

    /// `move.w #value,address.l`
    pub(crate) fn move_word_to_absolute(self, value: u16, address: u32) -> Self {
        self.word(0x33FC).word(value).long(address)
    }

    /// `move.b #value,address.l`
    pub(crate) fn move_byte_to_absolute(self, value: u8, address: u32) -> Self {
        self.word(0x13FC).word(u16::from(value)).long(address)
    }

    /// `move.b address.l,d0`
    pub(crate) fn move_byte_from_absolute(self, address: u32) -> Self {
        self.word(0x1039).long(address)
    }

    /// `addq.w #1,address.l`
    pub(crate) fn increment_word_at_absolute(self, address: u32) -> Self {
        self.word(0x5279).long(address)
    }

    /// `move.l #value,address.l`
    pub(crate) fn move_long_to_absolute(self, value: u32, address: u32) -> Self {
        self.word(0x23FC).long(value).long(address)
    }

    /// `eori.w #value,address.l`
    pub(crate) fn exclusive_or_word_at_absolute(self, value: u16, address: u32) -> Self {
        self.word(0x0A79).word(value).long(address)
    }

    /// `move.w source.l,destination.l`
    pub(crate) fn copy_word(self, source: u32, destination: u32) -> Self {
        self.word(0x33F9).long(source).long(destination)
    }

    /// `move.w address.l,d0`
    pub(crate) fn move_word_from_absolute(self, address: u32) -> Self {
        self.word(0x3039).long(address)
    }

    /// `move.w #value,sr`
    pub(crate) fn move_to_status_register(self, value: u16) -> Self {
        self.word(0x46FC).word(value)
    }

    /// Loop until the beam's line counter (low 8 bits) equals `line`:
    /// `.wait: cmpi.b #line,$DFF006.l / bne.s .wait`
    pub(crate) fn wait_for_line(self, line: u8) -> Self {
        self.word(0x0C39)
            .word(u16::from(line))
            .long(register::BEAM_POSITION)
            .word(0x66F6)
    }

    /// Park the CPU unless the word at `address` equals `value`:
    /// `cmpi.w #value,address.l / bne.s *`
    pub(crate) fn park_unless_word_equals(self, value: u16, address: u32) -> Self {
        self.word(0x0C79)
            .word(value)
            .long(address)
            .park_if_not_zero()
    }

    /// Park the CPU unless the byte at `address` equals `value`:
    /// `cmpi.b #value,address.l / bne.s *`
    pub(crate) fn park_unless_byte_equals(self, value: u8, address: u32) -> Self {
        self.word(0x0C39)
            .word(u16::from(value))
            .long(address)
            .park_if_not_zero()
    }

    /// Run `body` repeatedly until the word at `address` equals `value`:
    /// `.loop: body / cmpi.w #value,address.l / bne.s .loop`
    pub(crate) fn repeat_until_word_equals(self, body: Self, value: u16, address: u32) -> Self {
        let body_bytes = 2 * body.words.len();
        // bne.s counts from the word after it; the compare is 8 bytes.
        let back = i8::try_from(-((body_bytes + 8 + 2) as i32)).unwrap_or(i8::MIN);
        self.then(body)
            .word(0x0C79)
            .word(value)
            .long(address)
            .word(0x6600 | u16::from(back as u8))
    }

    /// Loop until the word at `address` equals `value`:
    /// `.wait: cmpi.w #value,address.l / bne.s .wait`
    pub(crate) fn wait_until_word_equals(self, value: u16, address: u32) -> Self {
        self.word(0x0C79).word(value).long(address).word(0x66F6)
    }

    /// Spend CPU time: `iterations` passes through a `trap #0` (whose
    /// handler must return) and a decrement.
    /// `move.l #iterations,d0 / .loop: trap #0 / subq.l #1,d0 / bne.s .loop`
    pub(crate) fn count_down_through_trap(self, iterations: u32) -> Self {
        self.word(0x203C)
            .long(iterations)
            .trap(0)
            .word(0x5380)
            .word(0x66FA)
    }

    /// `bne.s *`: park the CPU if the last result was non-zero.
    pub(crate) fn park_if_not_zero(self) -> Self {
        self.word(0x66FE)
    }

    /// `reset`: pulse the RESET line to the chips.
    pub(crate) fn reset_devices(self) -> Self {
        self.word(0x4E70)
    }

    /// `trap #number`
    pub(crate) fn trap(self, number: u8) -> Self {
        self.word(0x4E40 | u16::from(number & 0xF))
    }

    /// Park the CPU unless the longword at `address` equals `value`:
    /// `cmpi.l #value,address.l / bne.s *`
    pub(crate) fn park_unless_long_equals(self, value: u32, address: u32) -> Self {
        self.word(0x0CB9)
            .long(value)
            .long(address)
            .park_if_not_zero()
    }

    /// Store `bytes` at `address`, zero-padded to whole longwords.
    pub(crate) fn store_bytes(mut self, bytes: &[u8], address: u32) -> Self {
        for (index, chunk) in bytes.chunks(4).enumerate() {
            let mut long = [0; 4];
            long.get_mut(..chunk.len())
                .unwrap_or_default()
                .copy_from_slice(chunk);
            let at = address + 4 * index as u32;
            self = self.move_long_to_absolute(u32::from_be_bytes(long), at);
        }
        self
    }

    /// `nop`
    pub(crate) fn no_operation(self) -> Self {
        self.word(0x4E71)
    }

    /// `lea address.l,a7`: move the stack.
    pub(crate) fn load_stack_pointer(self, address: u32) -> Self {
        self.word(0x4FF9).long(address)
    }

    /// `jmp address.l`
    pub(crate) fn jump(self, address: u32) -> Self {
        self.word(0x4EF9).long(address)
    }

    /// `bra.s *`: park the CPU.
    pub(crate) fn branch_to_self(self) -> Self {
        self.word(0x60FE)
    }

    /// `rte`
    pub(crate) fn return_from_exception(self) -> Self {
        self.word(0x4E73)
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.words
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect()
    }
}

pub(crate) const PROGRAM_ADDRESS: u32 = 0x1000;
pub(crate) const HANDLER_ADDRESS: u32 = 0x3000;

/// Full channel volume.
pub(crate) const LOUD: u16 = 64;

/// Frames per PAL scan line: 227 colour clocks / 80.
pub(crate) const FRAMES_PER_LINE: f64 = 227.0 / 80.0;

/// Frames from enabling a channel's DMA to its first sample byte: two words
/// fetched, one DMA slot per line, then one period (200 colour clocks).
pub(crate) fn dma_startup_frames() -> usize {
    (2.0 * FRAMES_PER_LINE + 2.5).ceil() as usize
}

/// A machine with `loads` in chip RAM and the CPU started at `entry`.
pub(crate) fn started_machine(
    entry: u32,
    loads: &[(u32, &[u8])],
) -> Result<uade_core::Machine, uade_core::LoadError> {
    let mut machine = uade_core::Machine::new();
    for (address, bytes) in loads {
        machine.load(*address, bytes)?;
    }
    machine.start(entry);
    Ok(machine)
}
pub(crate) const SAMPLE_ADDRESS: u32 = 0x2000;

/// Length of every test sample: one 8-byte loop.
pub(crate) const SAMPLE_LENGTH: usize = 8;

/// One square-wave cycle: four bytes high, four low (signed 8-bit).
pub(crate) const SQUARE_WAVE: [u8; SAMPLE_LENGTH] =
    [0x40, 0x40, 0x40, 0x40, 0xC0, 0xC0, 0xC0, 0xC0];

/// A positive pulse: four bytes high, four at zero. Unlike the square wave
/// it changes if inverted.
pub(crate) const POSITIVE_PULSE: [u8; SAMPLE_LENGTH] = [0x40, 0x40, 0x40, 0x40, 0, 0, 0, 0];

/// Colour clocks each sample byte is held for.
pub(crate) const SAMPLE_PERIOD: u16 = 200;

/// Register writes that start `channel` looping the sample at
/// `SAMPLE_ADDRESS` by DMA.
pub(crate) fn start_looping_sample(program: Program, channel: Channel, volume: u16) -> Program {
    let length_in_words = (SAMPLE_LENGTH / 2) as u16;
    program
        .move_long_to_absolute(SAMPLE_ADDRESS, register::audio_location(channel))
        .move_word_to_absolute(length_in_words, register::audio_length(channel))
        .move_word_to_absolute(SAMPLE_PERIOD, register::audio_period(channel))
        .move_word_to_absolute(volume, register::audio_volume(channel))
        .move_word_to_absolute(
            register::SET | register::DMA_MASTER_ENABLE | channel.dma_bit(),
            register::DMA_CONTROL,
        )
}

/// Peak and trough of a stretch of one stereo side; `None` if empty.
pub(crate) fn extremes(samples: &[i16]) -> Option<(i16, i16)> {
    samples
        .iter()
        .copied()
        .fold(None, |range, sample| match range {
            None => Some((sample, sample)),
            Some((max, min)) => Some((max.max(sample), min.min(sample))),
        })
}

/// Frame indices where the signal goes from negative to non-negative.
pub(crate) fn rising_edges(samples: &[i16]) -> Vec<usize> {
    samples
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| matches!(pair, [a, b] if *a < 0 && *b >= 0))
        .map(|(index, _)| index + 1)
        .collect()
}

/// The peak of each run of positive samples.
pub(crate) fn positive_peaks(samples: &[i16]) -> Vec<i16> {
    samples
        .split(|sample| *sample <= 0)
        .filter_map(|run| run.iter().copied().max())
        .collect()
}

/// Reads `path` relative to the crate root. Paths follow the C tree:
/// score, players, eagleplayer.conf and the reference song.
pub(crate) fn uade_file(path: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
}
