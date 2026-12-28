// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Everything the CPU sees on its bus: chip RAM, the custom-chip registers
//! and Paula, plus the slice of Agnus that schedules audio DMA.
//!
//! Every address decodes to chip RAM, a known custom register, or nothing.
//! "Nothing" reads as zero and ignores writes, so no guest access can fail.

mod cias;

use cias::{CiaAddress, CiaInterrupts, Cias, in_cia_space};
use emu198x_commodore_paula_8364::{
    AudioField, Paula8364, PaulaAudioDmaState,
    bits::{
        ADKCON_USE_PER, ADKCON_USE_VOL, DMA_AUD, DMA_MASTER, INT_EXTER as EXTERNAL_REQUEST,
        INT_PORTS as PORTS_REQUEST, INT_SETCLR as SET_CLEAR, INT_VERTB as VERTICAL_BLANK_REQUEST,
    },
    decode::audio_register,
};
use m68k::AddressBus;

use crate::{ChannelState, LoadError, Machine};

const CHIP_RAM_SIZE: usize = Machine::CHIP_RAM_BYTES as usize;

/// Agnus drives only enough address lines for chip RAM, so DMA addresses
/// wrap within it.
const CHIP_ADDRESS_MASK: u32 = Machine::CHIP_RAM_BYTES - 1;
const _: () = assert!(Machine::CHIP_RAM_BYTES.is_power_of_two());

/// Colour clocks in one PAL scan line. Every PAL line has 227, as in UADE
/// (`MAXHPOS_PAL`); only NTSC alternates 227 and 228.
const COLOUR_CLOCKS_PER_LINE: u16 = 227;

/// Lines in one PAL frame (non-interlaced).
const LINES_PER_FRAME: u16 = 312;

/// Line position of channel zero's DMA slot; the others follow every
/// second colour clock (Hardware Reference Manual, DMA time slot chart).
const FIRST_AUDIO_SLOT: u16 = 0x0D;

const CUSTOM_REGISTERS: std::ops::RangeInclusive<u32> = 0xDF_F000..=0xDF_F1FF;

/// DMACON bits a write may change; the rest are status the chips report.
const DMA_CONTROL_WRITABLE: u16 = 0x07FF;

/// One of Paula's four audio channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioChannel {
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

    /// The channel whose DMA slot falls at `line_position`, if any.
    fn with_dma_slot_at(line_position: u16) -> Option<Self> {
        match line_position.wrapping_sub(FIRST_AUDIO_SLOT) {
            0 => Some(Self::Zero),
            2 => Some(Self::One),
            4 => Some(Self::Two),
            6 => Some(Self::Three),
            _ => None,
        }
    }

    fn index(self) -> u8 {
        self as u8
    }

    /// Whether, by ADKCON's `bits`, this channel drives the next one's
    /// volume or period, which mutes it.
    fn modulates(self, bits: u16) -> bool {
        let index = usize::from(self.index());
        let mask = ADKCON_USE_VOL.get(index).zip(ADKCON_USE_PER.get(index));
        mask.is_some_and(|(volume, period)| bits & (volume | period) != 0)
    }
}

/// DMA control (DMACON).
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

    fn audio_enabled(self, channel: AudioChannel) -> bool {
        let own = DMA_AUD.get(usize::from(channel.index())).copied();
        own.is_some_and(|own| self.0 & (DMA_MASTER | own) == DMA_MASTER | own)
    }
}

/// Where the video beam is: the time base for DMA slots and raster waits.
#[derive(Debug, Clone, Copy, Default)]
struct Beam {
    line: u16,
    /// Colour clocks since the start of the line.
    line_position: u16,
}

/// What the beam crossed in one colour clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BeamEvent {
    None,
    LineStart,
    FrameStart,
}

impl Beam {
    fn advance(&mut self) -> BeamEvent {
        self.line_position += 1;
        if self.line_position < COLOUR_CLOCKS_PER_LINE {
            return BeamEvent::None;
        }
        self.line_position = 0;
        self.line = (self.line + 1) % LINES_PER_FRAME;
        if self.line == 0 {
            BeamEvent::FrameStart
        } else {
            BeamEvent::LineStart
        }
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

    fn at(address: u32) -> Option<Self> {
        if !CUSTOM_REGISTERS.contains(&address) {
            return None;
        }
        let offset = u16::try_from((address - CUSTOM_REGISTERS.start()) & !1).ok()?;
        Self::decode(offset)
    }
}

/// Chip RAM as the host sees it while answering a guest call: big-endian
/// values, all-or-nothing copies, and nothing outside chip RAM.
pub(crate) struct GuestMemory<'a> {
    board: &'a mut Board,
}

impl<'a> GuestMemory<'a> {
    pub(crate) fn new(board: &'a mut Board) -> Self {
        Self { board }
    }

    /// The longword at `address`; zero outside chip RAM, as the guest
    /// would read it.
    pub(crate) fn long(&self, address: u32) -> u32 {
        self.board
            .chip_ram_bytes(address)
            .map_or(0, u32::from_be_bytes)
    }

    /// Writes nothing, and says so, if `address` is outside chip RAM.
    pub(crate) fn set_long(&mut self, address: u32, value: u32) -> bool {
        self.copy_in(address, &value.to_be_bytes())
    }

    /// `length` bytes at `address`; `None` unless all are in chip RAM.
    pub(crate) fn bytes(&self, address: u32, length: usize) -> Option<&[u8]> {
        let start = address as usize;
        self.board.chip_ram.get(start..start.checked_add(length)?)
    }

    /// The zero-terminated string at `address`, cut at `max_length` bytes;
    /// `None` outside chip RAM. UTF-8 if it is valid UTF-8 (so names the
    /// host wrote come back unchanged), else Latin-1, the Amiga's own
    /// character set.
    pub(crate) fn c_string(&self, address: u32, max_length: usize) -> Option<String> {
        let rest = self.board.chip_ram.get(address as usize..)?;
        let end = rest
            .iter()
            .take(max_length)
            .position(|byte| *byte == 0)
            .unwrap_or(max_length.min(rest.len()));
        let bytes = rest.get(..end)?;
        Some(match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => bytes.iter().copied().map(char::from).collect(),
        })
    }

    /// Writes `text` zero-terminated, as UTF-8 as UADE writes host names,
    /// so [`c_string`] reads it back unchanged. Cut on a character boundary
    /// to fit `capacity` bytes, terminator included.
    ///
    /// [`c_string`]: Self::c_string
    pub(crate) fn set_c_string(&mut self, address: u32, text: &str, capacity: usize) -> bool {
        let room = capacity.saturating_sub(1);
        let end = text
            .char_indices()
            .map(|(index, character)| index + character.len_utf8())
            .take_while(|end| *end <= room)
            .last()
            .unwrap_or(0);
        let mut bytes = text.as_bytes().get(..end).unwrap_or_default().to_vec();
        bytes.push(0);
        self.copy_in(address, &bytes)
    }

    /// Copies all of `bytes` to `address`, or nothing if they do not fit.
    pub(crate) fn copy_in(&mut self, address: u32, bytes: &[u8]) -> bool {
        self.board.load(address, bytes).is_ok()
    }
}

/// All chip state that a restart returns to power-on; chip RAM is not part
/// of it.
#[derive(Default)]
struct Chipset {
    paula: Paula8364,
    dma_control: DmaControl,
    beam: Beam,
    cias: Cias,
}

/// Latch the CIAs' new interrupts in Paula, where the CPU sees them.
fn request_cia_interrupts(paula: &mut Paula8364, raised: CiaInterrupts) {
    if raised.ports {
        paula.write_intreq(SET_CLEAR | PORTS_REQUEST);
    }
    if raised.external {
        paula.write_intreq(SET_CLEAR | EXTERNAL_REQUEST);
    }
}

pub(crate) struct Board {
    chip_ram: Vec<u8>,
    chipset: Chipset,
}

impl Board {
    pub(crate) fn new() -> Self {
        Self {
            chip_ram: vec![0; CHIP_RAM_SIZE],
            chipset: Chipset::default(),
        }
    }

    /// Back to power-on state, keeping chip RAM.
    pub(crate) fn reset_chipset(&mut self) {
        self.chipset = Chipset::default();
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

    /// Whether the guest has the LED (audio) filter switched on.
    pub(crate) fn led_filter_on(&self) -> bool {
        self.chipset.cias.led_filter_on()
    }

    /// The 68k interrupt priority level Paula is asserting.
    pub(crate) fn interrupt_level(&self) -> u8 {
        self.chipset.paula.compute_ipl()
    }

    /// Run the chipset for `colour_clocks`, adding each channel's output
    /// level to `levels`.
    ///
    /// The mix is these levels' sum (0+3 left, 1+2 right, as the Amiga
    /// wires them), so meters and what is heard come from one formula.
    pub(crate) fn run(&mut self, colour_clocks: u32, levels: &mut [f32; 4]) {
        // Once a call, as Paula's snapshot is too slow for every clock; a
        // call is far shorter than a sample.
        let playing = self.playing_channels();
        for _ in 0..colour_clocks {
            self.advance_colour_clock();
            self.add_channel_levels(playing, levels);
        }
    }

    /// Which channels sound. As in UADE, a stopped one is silent: Paula's
    /// latch holds its last sample, which would offset the notes after it.
    fn playing_channels(&self) -> [bool; 4] {
        self.chipset
            .paula
            .audio_diagnostic_snapshot()
            .channels
            .map(|channel| channel.state == PaulaAudioDmaState::Playing)
    }

    /// Each channel's term in Paula's mix (the crate's `mix_sample`, halved
    /// as in `mix_audio_stereo`, which sums two per side), with channels
    /// that modulate another muted as there. The crate's host gains are
    /// left out: they stay at their defaults, which change nothing.
    fn add_channel_levels(&self, playing: [bool; 4], levels: &mut [f32; 4]) {
        let paula = &self.chipset.paula;
        let modulators = paula.adkcon();
        for ((channel, playing), level) in AudioChannel::ALL.into_iter().zip(playing).zip(levels) {
            if !playing || channel.modulates(modulators) {
                continue;
            }
            if let Some(state) = paula.audio_state(channel.index()) {
                // Paula caps the volume at 64 when it is written.
                let volume = f32::from(state.volume) / 64.0;
                *level += f32::from(state.sample) / 128.0 * volume * 0.5;
            }
        }
    }

    /// Each channel's registers as Paula plays them.
    pub(crate) fn channel_states(&self) -> [ChannelState; 4] {
        let Chipset {
            paula, dma_control, ..
        } = &self.chipset;
        AudioChannel::ALL.map(|channel| {
            let state = paula.audio_state(channel.index());
            ChannelState {
                period: state.map_or(0, |state| state.period),
                volume: state.map_or(0, |state| state.volume),
                dma: dma_control.audio_enabled(channel),
                modulates: channel.modulates(paula.adkcon()),
            }
        })
    }

    /// Grant this colour clock's audio DMA slot, if any, step Paula, and
    /// raise the beam's interrupts.
    fn advance_colour_clock(&mut self) {
        let Chipset {
            paula,
            dma_control,
            beam,
            cias,
        } = &mut self.chipset;
        let slot = AudioChannel::with_dma_slot_at(beam.line_position);
        let chip_ram = &self.chip_ram;
        paula.tick_audio_cck(
            dma_control.bits(),
            slot.map(AudioChannel::index),
            |address| {
                let address = (address & CHIP_ADDRESS_MASK) as usize;
                chip_ram.get(address).copied().unwrap_or(0)
            },
        );
        let beam_event = beam.advance();
        if beam_event == BeamEvent::FrameStart {
            paula.write_intreq(SET_CLEAR | VERTICAL_BLANK_REQUEST);
        }
        request_cia_interrupts(paula, cias.advance(beam_event));
    }

    fn read_custom(&self, register: CustomRegister) -> u16 {
        let Chipset {
            paula,
            dma_control,
            beam,
            ..
        } = &self.chipset;
        match register {
            CustomRegister::DmaControlRead => dma_control.bits(),
            CustomRegister::BeamPositionHigh => beam.line >> 8,
            CustomRegister::BeamPosition => (beam.line & 0xFF) << 8 | beam.line_position,
            CustomRegister::AudioControlRead => paula.adkcon(),
            CustomRegister::InterruptEnableRead => paula.intena(),
            CustomRegister::InterruptRequestRead => paula.intreq(),
            CustomRegister::Audio { channel, field } => paula.read_audio(channel.index(), field),
            // Write-only registers read as zero.
            CustomRegister::DmaControl
            | CustomRegister::InterruptEnable
            | CustomRegister::InterruptRequest
            | CustomRegister::AudioControl => 0,
        }
    }

    fn write_custom(&mut self, register: CustomRegister, value: u16) {
        let Chipset {
            paula, dma_control, ..
        } = &mut self.chipset;
        match register {
            CustomRegister::DmaControl => {
                dma_control.apply_set_clear(value);
                // The Paula crate asks boards to sync DMA enables when the
                // write lands, so a retained DMA transfer sees the
                // channel's current mode.
                paula.sync_audio_dma_control(dma_control.bits());
            }
            CustomRegister::InterruptEnable => paula.write_intena(value),
            CustomRegister::InterruptRequest => paula.write_intreq(value),
            CustomRegister::AudioControl => paula.write_adkcon(value),
            CustomRegister::Audio { channel, field } => {
                paula.write_audio(channel.index(), field, value);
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

    /// `N` bytes of chip RAM from `address`, if all of them are inside it.
    fn chip_ram_bytes<const N: usize>(&self, address: u32) -> Option<[u8; N]> {
        let start = address as usize;
        self.chip_ram
            .get(start..start.checked_add(N)?)?
            .try_into()
            .ok()
    }

    fn chip_ram_bytes_mut<const N: usize>(&mut self, address: u32) -> Option<&mut [u8]> {
        let start = address as usize;
        self.chip_ram.get_mut(start..start.checked_add(N)?)
    }
}

// Each access tries chip RAM in one slice first (the common case), then the
// custom registers; anything else, including a word straddling the end of
// chip RAM, falls back to bytes so it behaves like the bytes it covers.
// Except CIA space: as in UAE, a word or long access there is one byte
// access at its last byte, so it has one register's side effects at most.
impl AddressBus for Board {
    /// The RESET instruction. UADE resets every chip, beam and CIA
    /// time of day included, so the chipset restarts as at power-on.
    /// The LED filter keeps its state: UADE's CIA reset leaves it alone.
    fn reset_devices(&mut self) {
        let led_filter_on = self.led_filter_on();
        self.reset_chipset();
        self.chipset.cias.set_led_filter_on(led_filter_on);
    }

    fn read_byte(&mut self, address: u32) -> u8 {
        if let Some([byte]) = self.chip_ram_bytes(address) {
            return byte;
        }
        if let Some(cia) = CiaAddress::at(address) {
            return self.chipset.cias.read(cia);
        }
        let Some(register) = CustomRegister::at(address) else {
            return 0;
        };
        let [high, low] = self.read_custom(register).to_be_bytes();
        if address & 1 == 0 { high } else { low }
    }

    fn read_word(&mut self, address: u32) -> u16 {
        if let Some(bytes) = self.chip_ram_bytes(address) {
            return u16::from_be_bytes(bytes);
        }
        if let Some(register) = CustomRegister::at(address) {
            return self.read_custom(register);
        }
        if in_cia_space(address) {
            return u16::from(self.read_byte(address.wrapping_add(1)));
        }
        u16::from_be_bytes([
            self.read_byte(address),
            self.read_byte(address.wrapping_add(1)),
        ])
    }

    fn read_long(&mut self, address: u32) -> u32 {
        if let Some(bytes) = self.chip_ram_bytes(address) {
            return u32::from_be_bytes(bytes);
        }
        if in_cia_space(address) {
            return u32::from(self.read_byte(address.wrapping_add(3)));
        }
        let [high_0, high_1] = self.read_word(address).to_be_bytes();
        let [low_0, low_1] = self.read_word(address.wrapping_add(2)).to_be_bytes();
        u32::from_be_bytes([high_0, high_1, low_0, low_1])
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        if let Some(destination) = self.chip_ram_bytes_mut::<1>(address) {
            destination.copy_from_slice(&[value]);
        } else if let Some(cia) = CiaAddress::at(address) {
            self.chipset.cias.write(cia, value);
        } else if let Some(register) = CustomRegister::at(address) {
            // A 68000 byte write drives the same byte on both data-bus halves,
            // and the custom chips always latch the full word.
            self.write_custom(register, u16::from_be_bytes([value, value]));
        }
    }

    fn write_word(&mut self, address: u32, value: u16) {
        if let Some(destination) = self.chip_ram_bytes_mut::<2>(address) {
            destination.copy_from_slice(&value.to_be_bytes());
        } else if let Some(register) = CustomRegister::at(address) {
            self.write_custom(register, value);
        } else if in_cia_space(address) {
            let [_, low] = value.to_be_bytes();
            self.write_byte(address.wrapping_add(1), low);
        } else {
            let [high, low] = value.to_be_bytes();
            self.write_byte(address, high);
            self.write_byte(address.wrapping_add(1), low);
        }
    }

    fn write_long(&mut self, address: u32, value: u32) {
        if let Some(destination) = self.chip_ram_bytes_mut::<4>(address) {
            destination.copy_from_slice(&value.to_be_bytes());
            return;
        }
        if in_cia_space(address) {
            let [.., low] = value.to_be_bytes();
            self.write_byte(address.wrapping_add(3), low);
            return;
        }
        let [high_0, high_1, low_0, low_1] = value.to_be_bytes();
        self.write_word(address, u16::from_be_bytes([high_0, high_1]));
        self.write_word(address.wrapping_add(2), u16::from_be_bytes([low_0, low_1]));
    }
}
