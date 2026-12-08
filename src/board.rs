//! Everything the CPU sees on its bus: chip RAM, the custom-chip registers
//! and Paula, plus the slice of Agnus that schedules audio DMA.
//!
//! Every address decodes to chip RAM, a known custom register, or nothing.
//! "Nothing" reads as zero and ignores writes, so no guest access can fail.

use emu198x_commodore_paula_8364::{AudioField, Paula8364, decode::audio_register};
use m68k::AddressBus;

use crate::{LoadError, Machine};

const CHIP_RAM_SIZE: usize = Machine::CHIP_RAM_BYTES as usize;

/// Agnus drives only enough address lines for chip RAM, so DMA addresses
/// wrap within it.
const CHIP_ADDRESS_MASK: u32 = Machine::CHIP_RAM_BYTES - 1;
const _: () = assert!(Machine::CHIP_RAM_BYTES.is_power_of_two());

/// Colour clocks in one PAL scan line (the real line alternates 227/228;
/// audio only needs each channel's slot to recur once a line).
const COLOUR_CLOCKS_PER_LINE: u16 = 227;

/// Lines in one PAL frame (non-interlaced).
const LINES_PER_FRAME: u16 = 312;

/// Line position of channel zero's DMA slot; the others follow every
/// second colour clock (Hardware Reference Manual, DMA time slot chart).
const FIRST_AUDIO_SLOT: u16 = 0x0D;

const CUSTOM_REGISTERS: std::ops::RangeInclusive<u32> = 0xDF_F000..=0xDF_F1FF;

/// Bit 15 of DMACON/INTENA/INTREQ/ADKCON writes: set (1) or clear (0) the
/// other bits that are 1.
const SET_CLEAR: u16 = 0x8000;

/// DMACON bits a write may change; the rest are status the chips report.
const DMA_CONTROL_WRITABLE: u16 = 0x07FF;

/// One of Paula's four audio channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioChannel {
    Zero,
    One,
    Two,
    Three,
}

impl AudioChannel {
    const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];

    fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index)).copied()
    }

    fn index(self) -> u8 {
        self as u8
    }
}

/// DMA control (DMACON). Only the bits audio needs are named.
#[derive(Debug, Clone, Copy, Default)]
struct DmaControl(u16);

impl DmaControl {
    fn apply_set_clear(&mut self, write: u16) {
        let bits = write & DMA_CONTROL_WRITABLE;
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
    /// VPOSR: the line counter's top bit.
    BeamPositionHigh,
    /// VHPOSR: the line counter's low byte and the position on the line.
    BeamPosition,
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
            0x004 => Self::BeamPositionHigh,
            0x006 => Self::BeamPosition,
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

/// Output levels summed over some colour clocks; each clock contributes at
/// most ±1.0 per side.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StereoSum {
    pub(crate) left: f32,
    pub(crate) right: f32,
}

pub(crate) struct Board {
    chip_ram: Vec<u8>,
    paula: Paula8364,
    dma_control: DmaControl,
    line_position: u16,
    line: u16,
    /// Set by writes that change what the CPU or Paula must see at once;
    /// the CPU then stops at the next instruction boundary to resync.
    boundary_requested: bool,
}

impl Board {
    pub(crate) fn new() -> Self {
        Self {
            chip_ram: vec![0; CHIP_RAM_SIZE],
            paula: Paula8364::new(),
            dma_control: DmaControl::default(),
            line_position: 0,
            line: 0,
            boundary_requested: false,
        }
    }

    /// Back to power-on state, keeping chip RAM: Paula, DMA control and
    /// the beam all restart.
    pub(crate) fn reset_chipset(&mut self) {
        self.paula = Paula8364::new();
        self.dma_control = DmaControl::default();
        self.line_position = 0;
        self.line = 0;
        self.boundary_requested = false;
    }

    /// Writes `bytes` at `address` only if all of them fit in chip RAM.
    pub(crate) fn load(&mut self, address: u32, bytes: &[u8]) -> Result<(), LoadError> {
        let start = address as usize;
        let destination = start
            .checked_add(bytes.len())
            .and_then(|end| self.chip_ram.get_mut(start..end))
            .ok_or(LoadError::OutOfRange {
                address,
                length: bytes.len(),
            })?;
        destination.copy_from_slice(bytes);
        Ok(())
    }

    /// The 68k interrupt priority level Paula is asserting.
    pub(crate) fn interrupt_level(&self) -> u8 {
        self.paula.compute_ipl()
    }

    /// Run the chipset for `colour_clocks` and return the summed output.
    pub(crate) fn run(&mut self, colour_clocks: u32) -> StereoSum {
        let mut sum = StereoSum::default();
        for _ in 0..colour_clocks {
            self.advance_colour_clock();
            // The crate wires channels 1+2 left and 0+3 right; the Amiga
            // board (and C UADE) wire 0+3 left and 1+2 right.
            let (channels_one_and_two, channels_zero_and_three) = self.paula.mix_audio_stereo();
            sum.left += channels_zero_and_three;
            sum.right += channels_one_and_two;
        }
        sum
    }

    /// Grant this colour clock's audio DMA slot, if any, and step Paula.
    fn advance_colour_clock(&mut self) {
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
            |address| {
                let address = (address & CHIP_ADDRESS_MASK) as usize;
                chip_ram.get(address).copied().unwrap_or(0)
            },
        );
        self.line_position += 1;
        if self.line_position == COLOUR_CLOCKS_PER_LINE {
            self.line_position = 0;
            self.line = (self.line + 1) % LINES_PER_FRAME;
        }
    }

    fn read_custom(&self, register: CustomRegister) -> u16 {
        match register {
            CustomRegister::DmaControlRead => self.dma_control.bits(),
            CustomRegister::BeamPositionHigh => self.line >> 8,
            CustomRegister::BeamPosition => (self.line & 0xFF) << 8 | self.line_position,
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
            CustomRegister::DmaControl => {
                self.dma_control.apply_set_clear(value);
                // A channel switched off and on again within one CPU slice
                // must still restart, so Paula sees each change as it lands.
                self.paula.sync_audio_dma_control(self.dma_control.bits());
                self.boundary_requested = true;
            }
            CustomRegister::InterruptEnable => {
                self.paula.write_intena(value);
                self.boundary_requested = true;
            }
            CustomRegister::InterruptRequest => {
                self.paula.write_intreq(value);
                self.boundary_requested = true;
            }
            CustomRegister::AudioControl => self.paula.write_adkcon(value),
            CustomRegister::Audio { channel, field } => {
                self.paula.write_audio(channel.index(), field, value);
            }
            // Read-only registers ignore writes.
            CustomRegister::DmaControlRead
            | CustomRegister::BeamPositionHigh
            | CustomRegister::BeamPosition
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
    fn take_boundary_request(&mut self) -> bool {
        std::mem::take(&mut self.boundary_requested)
    }

    fn read_byte(&mut self, address: u32) -> u8 {
        if let Some(byte) = self.chip_ram.get(address as usize) {
            return *byte;
        }
        let Some(register) = Self::custom_register_at(address) else {
            return 0;
        };
        let [high, low] = self.read_custom(register).to_be_bytes();
        if address & 1 == 0 { high } else { low }
    }

    fn read_word(&mut self, address: u32) -> u16 {
        if let Some(register) = Self::custom_register_at(address) {
            return self.read_custom(register);
        }
        // Byte by byte, so a word straddling the end of chip RAM behaves
        // like the two byte accesses it covers.
        u16::from_be_bytes([
            self.read_byte(address),
            self.read_byte(address.wrapping_add(1)),
        ])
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
        let [high, low] = value.to_be_bytes();
        self.write_byte(address, high);
        self.write_byte(address.wrapping_add(1), low);
    }

    fn write_long(&mut self, address: u32, value: u32) {
        self.write_word(address, (value >> 16) as u16);
        self.write_word(address.wrapping_add(2), value as u16);
    }
}
