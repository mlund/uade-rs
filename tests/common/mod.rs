//! Test-only 68000 program builder. No assembler is installed, so test
//! programs are encoded by hand; each method is one instruction.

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
    /// Beam position: line counter (low 8 bits) in the high byte,
    /// horizontal position in the low byte.
    pub(crate) const BEAM_POSITION: u32 = 0xDF_F006;
    pub(crate) const INTERRUPT_ENABLE: u32 = 0xDF_F09A;
    pub(crate) const INTERRUPT_REQUEST: u32 = 0xDF_F09C;

    /// Write bit 15 to set the other 1 bits; leave it clear to clear them.
    pub(crate) const SET: u16 = 0x8000;
    /// DMA control: master enable for all DMA.
    pub(crate) const DMA_MASTER_ENABLE: u16 = 1 << 9;
    /// Interrupt enable: master enable for all interrupts.
    pub(crate) const INTERRUPT_MASTER_ENABLE: u16 = 1 << 14;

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

    /// `move.w #value,address.l`
    pub(crate) fn move_word_to_absolute(self, value: u16, address: u32) -> Self {
        self.word(0x33FC).word(value).long(address)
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

    /// `bne.s *`: park the CPU if the last result was non-zero.
    pub(crate) fn park_if_not_zero(self) -> Self {
        self.word(0x66FE)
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
pub(crate) const SAMPLE_ADDRESS: u32 = 0x2000;

/// One square-wave cycle: four bytes high, four low (signed 8-bit).
pub(crate) const SQUARE_WAVE: [u8; 8] = [0x40, 0x40, 0x40, 0x40, 0xC0, 0xC0, 0xC0, 0xC0];

/// Colour clocks each sample byte is held for.
pub(crate) const SQUARE_WAVE_PERIOD: u16 = 200;

/// Register writes that start `channel` looping `SQUARE_WAVE` by DMA.
pub(crate) fn start_square_wave(program: Program, channel: Channel, volume: u16) -> Program {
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
