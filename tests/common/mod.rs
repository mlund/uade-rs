//! Test-only 68000 program builder. No assembler is installed, so test
//! programs are encoded by hand; each method is one instruction.

/// One of Paula's four audio channels, as a guest program addresses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Zero,
    One,
    Two,
    Three,
}

impl Channel {
    pub const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    fn number(self) -> u16 {
        self as u16
    }

    /// This channel's bit in DMA control and in the interrupt registers.
    pub fn dma_bit(self) -> u16 {
        1 << self.number()
    }

    pub fn interrupt_bit(self) -> u16 {
        1 << (7 + self.number())
    }
}

/// Custom-chip register addresses and bits: the guest-facing interface.
pub mod register {
    use super::Channel;

    pub const DMA_CONTROL: u32 = 0xDF_F096;
    pub const INTERRUPT_ENABLE: u32 = 0xDF_F09A;
    pub const INTERRUPT_REQUEST: u32 = 0xDF_F09C;

    /// Write bit 15 to set the other 1 bits; leave it clear to clear them.
    pub const SET: u16 = 0x8000;
    /// DMA control: master enable for all DMA.
    pub const DMA_MASTER_ENABLE: u16 = 1 << 9;
    /// Interrupt enable: master enable for all interrupts.
    pub const INTERRUPT_MASTER_ENABLE: u16 = 1 << 14;

    fn audio(channel: Channel) -> u32 {
        0xDF_F0A0 + 0x10 * u32::from(channel.number())
    }
    pub fn audio_location(channel: Channel) -> u32 {
        audio(channel)
    }
    pub fn audio_length(channel: Channel) -> u32 {
        audio(channel) + 4
    }
    pub fn audio_period(channel: Channel) -> u32 {
        audio(channel) + 6
    }
    pub fn audio_volume(channel: Channel) -> u32 {
        audio(channel) + 8
    }
}

/// 68000 status register values.
pub mod status {
    /// Supervisor mode, interrupt mask 0: every level is taken.
    pub const SUPERVISOR_INTERRUPTS_ENABLED: u16 = 0x2000;
}

/// Big-endian 68000 machine code under construction.
#[derive(Default)]
pub struct Program {
    words: Vec<u16>,
}

impl Program {
    pub fn new() -> Self {
        Self::default()
    }

    fn long(mut self, value: u32) -> Self {
        self.words.push((value >> 16) as u16);
        self.words.push(value as u16);
        self
    }

    fn word(mut self, value: u16) -> Self {
        self.words.push(value);
        self
    }

    /// `move.w #value,address.l`
    pub fn move_word_to_absolute(self, value: u16, address: u32) -> Self {
        self.word(0x33FC).word(value).long(address)
    }

    /// `move.l #value,address.l`
    pub fn move_long_to_absolute(self, value: u32, address: u32) -> Self {
        self.word(0x23FC)
            .word((value >> 16) as u16)
            .word(value as u16)
            .long(address)
    }

    /// `move.w address.l,d0`
    pub fn move_word_from_absolute(self, address: u32) -> Self {
        self.word(0x3039).long(address)
    }

    /// `move.w #value,sr`
    pub fn move_to_status_register(self, value: u16) -> Self {
        self.word(0x46FC).word(value)
    }

    /// `bra.s *`: park the CPU.
    pub fn branch_to_self(self) -> Self {
        self.word(0x60FE)
    }

    /// `rte`
    pub fn return_from_exception(self) -> Self {
        self.word(0x4E73)
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.words
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect()
    }
}

pub const PROGRAM_ADDRESS: u32 = 0x1000;
pub const SAMPLE_ADDRESS: u32 = 0x2000;

/// One square-wave cycle: four bytes high, four low (signed 8-bit).
pub const SQUARE_WAVE: [u8; 8] = [0x40, 0x40, 0x40, 0x40, 0xC0, 0xC0, 0xC0, 0xC0];

/// Colour clocks each sample byte is held for.
pub const SQUARE_WAVE_PERIOD: u16 = 200;

/// Register writes that start `channel` looping `SQUARE_WAVE` by DMA.
pub fn start_square_wave(program: Program, channel: Channel, volume: u16) -> Program {
    let length_in_words = (SQUARE_WAVE.len() / 2) as u16;
    program
        .move_long_to_absolute(SAMPLE_ADDRESS, register::audio_location(channel))
        .move_word_to_absolute(length_in_words, register::audio_length(channel))
        .move_word_to_absolute(SQUARE_WAVE_PERIOD, register::audio_period(channel))
        .move_word_to_absolute(volume, register::audio_volume(channel))
        .move_word_to_absolute(
            register::SET | register::DMA_MASTER_ENABLE | channel.dma_bit(),
            register::DMA_CONTROL,
        )
}

/// Peak and trough of a stretch of one stereo side.
pub fn extremes(samples: impl Iterator<Item = i16>) -> (i16, i16) {
    samples.fold((i16::MIN, i16::MAX), |(max, min), sample| {
        (max.max(sample), min.min(sample))
    })
}

/// Frame indices where the signal goes from negative to non-negative.
pub fn rising_edges(samples: &[i16]) -> Vec<usize> {
    samples
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| matches!(pair, [a, b] if *a < 0 && *b >= 0))
        .map(|(index, _)| index + 1)
        .collect()
}
