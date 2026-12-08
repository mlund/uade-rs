//! Everything the CPU sees on its bus: chip RAM, the custom-chip registers
//! and Paula, plus the slice of Agnus that schedules audio DMA.
//!
//! Every address decodes to chip RAM, a known custom register, or nothing.
//! "Nothing" reads as zero and ignores writes, so no guest access can fail.

use emu198x_commodore_paula_8364::{AudioField, Paula8364, decode::audio_register};
use m68k::AddressBus;

/// 512 KiB, as on an A500.
pub(crate) const CHIP_RAM_SIZE: usize = 512 * 1024;

/// Colour clocks in one PAL scan line (the real line alternates 227/228;
/// audio only needs each channel's slot to recur once a line).
const COLOUR_CLOCKS_PER_LINE: u16 = 227;

/// Line position of channel zero's DMA slot; the others follow every
/// second colour clock (Hardware Reference Manual, DMA time slot chart).
const FIRST_AUDIO_SLOT: u16 = 0x0D;

const CUSTOM_REGISTERS: std::ops::RangeInclusive<u32> = 0xDF_F000..=0xDF_F1FF;

/// Bit 15 of DMACON/INTENA/INTREQ/ADKCON writes: set (1) or clear (0) the
/// other bits that are 1.
const SET_CLEAR: u16 = 0x8000;

/// One of Paula's four audio channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioChannel {
    Zero,
    One,
    Two,
    Three,
}

impl AudioChannel {
    pub(crate) const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index)).copied()
    }

    fn index(self) -> u8 {
        self as u8
    }

    /// Hard-wired on the board: 0 and 3 left, 1 and 2 right.
    pub(crate) fn side(self) -> StereoSide {
        match self {
            Self::Zero | Self::Three => StereoSide::Left,
            Self::One | Self::Two => StereoSide::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StereoSide {
    Left,
    Right,
}

/// DMA control (DMACON). Only the bits audio needs are named.
#[derive(Debug, Clone, Copy, Default)]
struct DmaControl(u16);

impl DmaControl {
    fn apply_set_clear(&mut self, write: u16) {
        let bits = write & !SET_CLEAR;
        if write & SET_CLEAR == 0 {
            self.0 &= !bits;
        } else {
            self.0 |= bits;
        }
    }

    fn bits(self) -> u16 {
        self.0
    }
}

/// A custom-chip register, decoded from its offset in `$DFF000..$DFF1FF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomRegister {
    /// DMACONR
    DmaControlRead,
    /// ADKCONR
    AudioControlRead,
    /// INTENAR
    InterruptEnableRead,
    /// INTREQR
    InterruptRequestRead,
    /// DMACON
    DmaControl,
    /// INTENA
    InterruptEnable,
    /// INTREQ
    InterruptRequest,
    /// ADKCON
    AudioControl,
    /// AUDxLCH .. AUDxDAT
    Audio {
        channel: AudioChannel,
        field: AudioField,
    },
}

impl CustomRegister {
    fn decode(offset: u16) -> Option<Self> {
        Some(match offset {
            0x002 => Self::DmaControlRead,
            0x010 => Self::AudioControlRead,
            0x01C => Self::InterruptEnableRead,
            0x01E => Self::InterruptRequestRead,
            0x096 => Self::DmaControl,
            0x09A => Self::InterruptEnable,
            0x09C => Self::InterruptRequest,
            0x09E => Self::AudioControl,
            _ => {
                let (index, field) = audio_register(offset)?;
                Self::Audio {
                    channel: AudioChannel::from_index(index)?,
                    field,
                }
            }
        })
    }
}

pub(crate) struct Board {
    chip_ram: Vec<u8>,
    paula: Paula8364,
    dma_control: DmaControl,
    line_position: u16,
}

impl Board {
    pub(crate) fn new() -> Self {
        Self {
            chip_ram: vec![0; CHIP_RAM_SIZE],
            paula: Paula8364::new(),
            dma_control: DmaControl::default(),
            line_position: 0,
        }
    }

    /// Writes `bytes` at `address` only if all of them fit in chip RAM.
    pub(crate) fn load(&mut self, address: u32, bytes: &[u8]) -> bool {
        let start = address as usize;
        match start
            .checked_add(bytes.len())
            .and_then(|end| self.chip_ram.get_mut(start..end))
        {
            Some(destination) => {
                destination.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }

    /// The 68k interrupt priority level Paula is asserting.
    pub(crate) fn interrupt_level(&self) -> u8 {
        self.paula.compute_ipl()
    }

    /// Advance one colour clock: grant this clock's audio DMA slot, if any,
    /// and step Paula's output.
    pub(crate) fn advance_colour_clock(&mut self) {
        let slot = self
            .line_position
            .checked_sub(FIRST_AUDIO_SLOT)
            .filter(|offset| offset % 2 == 0)
            .and_then(|offset| u8::try_from(offset / 2).ok())
            .and_then(AudioChannel::from_index);
        let chip_ram = &self.chip_ram;
        self.paula.tick_audio_cck(
            self.dma_control.bits(),
            slot.map(AudioChannel::index),
            |address| chip_ram.get(address as usize).copied().unwrap_or(0),
        );
        self.line_position = (self.line_position + 1) % COLOUR_CLOCKS_PER_LINE;
    }

    /// Current analogue output per side, full scale ±1.0.
    pub(crate) fn output(&self) -> (f32, f32) {
        // The crate wires 1+2 left and 0+3 right; the board does the reverse.
        let (channels_one_and_two, channels_zero_and_three) = self.paula.mix_audio_stereo();
        debug_assert_eq!(AudioChannel::Zero.side(), StereoSide::Left);
        (channels_zero_and_three, channels_one_and_two)
    }

    fn read_custom(&self, register: CustomRegister) -> u16 {
        match register {
            CustomRegister::DmaControlRead => self.dma_control.bits(),
            CustomRegister::AudioControlRead => self.paula.adkcon(),
            CustomRegister::InterruptEnableRead => self.paula.intena(),
            CustomRegister::InterruptRequestRead => self.paula.intreq(),
            CustomRegister::Audio { channel, field } => {
                self.paula.read_audio(channel.index(), field)
            }
            // Write-only registers read as zero.
            CustomRegister::DmaControl
            | CustomRegister::InterruptEnable
            | CustomRegister::InterruptRequest
            | CustomRegister::AudioControl => 0,
        }
    }

    fn write_custom(&mut self, register: CustomRegister, value: u16) {
        match register {
            CustomRegister::DmaControl => self.dma_control.apply_set_clear(value),
            CustomRegister::InterruptEnable => self.paula.write_intena(value),
            CustomRegister::InterruptRequest => self.paula.write_intreq(value),
            CustomRegister::AudioControl => self.paula.write_adkcon(value),
            CustomRegister::Audio { channel, field } => {
                self.paula.write_audio(channel.index(), field, value);
            }
            // Read-only registers ignore writes.
            CustomRegister::DmaControlRead
            | CustomRegister::AudioControlRead
            | CustomRegister::InterruptEnableRead
            | CustomRegister::InterruptRequestRead => {}
        }
    }

    fn custom_register_at(address: u32) -> Option<CustomRegister> {
        if !CUSTOM_REGISTERS.contains(&address) {
            return None;
        }
        let offset = u16::try_from((address - CUSTOM_REGISTERS.start()) & !1).ok()?;
        CustomRegister::decode(offset)
    }
}

impl AddressBus for Board {
    fn read_byte(&mut self, address: u32) -> u8 {
        if let Some(byte) = self.chip_ram.get(address as usize) {
            return *byte;
        }
        let [high, low] = self.read_word(address & !1).to_be_bytes();
        if address & 1 == 0 { high } else { low }
    }

    fn read_word(&mut self, address: u32) -> u16 {
        if let Some(register) = Self::custom_register_at(address) {
            return self.read_custom(register);
        }
        let start = address as usize;
        match self.chip_ram.get(start..start.saturating_add(2)) {
            Some(&[high, low]) => u16::from_be_bytes([high, low]),
            _ => 0,
        }
    }

    fn read_long(&mut self, address: u32) -> u32 {
        let high = self.read_word(address);
        let low = self.read_word(address.wrapping_add(2));
        u32::from(high) << 16 | u32::from(low)
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        if let Some(byte) = self.chip_ram.get_mut(address as usize) {
            *byte = value;
        } else if let Some(register) = Self::custom_register_at(address) {
            // A 68000 byte write drives the same byte on both data-bus halves,
            // and the custom chips always latch the full word.
            self.write_custom(register, u16::from_be_bytes([value, value]));
        }
    }

    fn write_word(&mut self, address: u32, value: u16) {
        if let Some(register) = Self::custom_register_at(address) {
            self.write_custom(register, value);
            return;
        }
        let start = address as usize;
        if let Some(destination) = self.chip_ram.get_mut(start..start.saturating_add(2)) {
            destination.copy_from_slice(&value.to_be_bytes());
        }
    }

    fn write_long(&mut self, address: u32, value: u32) {
        self.write_word(address, (value >> 16) as u16);
        self.write_word(address.wrapping_add(2), value as u16);
    }
}
