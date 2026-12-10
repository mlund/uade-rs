// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! The two 8520 CIAs: the timers replayers take their tempo from. CIA-A
//! port A bit 1 also switches the audio filter; it is stored but the filter
//! is not emulated.

use super::BeamEvent;
use emu198x_mos_cia_8520::{
    Cia8520, Cia8520DiagnosticSnapshot,
    bits::{CR_LOAD, CR_RUNMODE, CR_START, CRA_INMODE, CRB_INMODE_MASK, CRB_INMODE_PHI2},
};

/// Colour clocks per CIA E-clock pulse (E = CPU clock / 10).
const COLOUR_CLOCKS_PER_E_CLOCK: u8 = 5;

/// Both CIAs sit in `$BF0000..$BFFFFF`, one register every 256 bytes.
const CIA_SPACE: std::ops::RangeInclusive<u32> = 0xBF_0000..=0xBF_FFFF;

/// Address bits that pick the chip: CIA-A is wired to the low data-bus
/// byte (odd addresses, A12 low selects it), CIA-B to the high byte (even
/// addresses, A13 low selects it).
const CHIP_SELECT_BITS: u32 = 0x3001;
const SELECTS_CIA_A: u32 = 0x2001;
const SELECTS_CIA_B: u32 = 0x1000;
// Real hardware also selects a chip when the other select bit is low too
// (both at once, e.g. $BFC001). UAE, and so UADE's players, only decode
// the patterns above; mirrors read as unmapped.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CiaChip {
    /// Interrupts on level 2 (PORTS); its TOD counts frames.
    A,
    /// Interrupts on level 6 (EXTER); its TOD counts lines.
    B,
}

/// A CIA register; the value is the chip's register number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum CiaRegister {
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

impl CiaRegister {
    /// `None` for register `$B`, which is not connected.
    fn decode(number: u32) -> Option<Self> {
        Some(match number {
            0x0 => Self::PortA,
            0x1 => Self::PortB,
            0x2 => Self::PortADirection,
            0x3 => Self::PortBDirection,
            0x4 => Self::TimerALow,
            0x5 => Self::TimerAHigh,
            0x6 => Self::TimerBLow,
            0x7 => Self::TimerBHigh,
            0x8 => Self::TimeOfDayLow,
            0x9 => Self::TimeOfDayMiddle,
            0xA => Self::TimeOfDayHigh,
            0xC => Self::SerialData,
            0xD => Self::InterruptControl,
            0xE => Self::ControlA,
            0xF => Self::ControlB,
            _ => return None,
        })
    }

    fn number(self) -> u8 {
        self as u8
    }
}

/// A byte address decoded to a chip and register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CiaAddress {
    chip: CiaChip,
    register: CiaRegister,
}

/// Whether `address` is in the CIAs' address space, register or not.
pub(crate) fn in_cia_space(address: u32) -> bool {
    CIA_SPACE.contains(&address)
}

impl CiaAddress {
    /// `None` for anything that is not a CIA register.
    pub(crate) fn at(address: u32) -> Option<Self> {
        if !in_cia_space(address) {
            return None;
        }
        let chip = match address & CHIP_SELECT_BITS {
            SELECTS_CIA_A => CiaChip::A,
            SELECTS_CIA_B => CiaChip::B,
            _ => return None,
        };
        let register = CiaRegister::decode((address >> 8) & 0xF)?;
        Some(Self { chip, register })
    }
}

/// Which CIAs request an interrupt; the board latches each in Paula.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CiaInterrupts {
    /// CIA-A, level 2.
    pub(crate) ports: bool,
    /// CIA-B, level 6.
    pub(crate) external: bool,
}

/// Whether `chip` requests an interrupt after an event in it.
///
/// As UAE does (and so UADE's players expect): every event, masked or not,
/// requests one while any enabled event is pending. So a request cleared
/// without reading the chip comes back with the next event, and a handler
/// that clears the request before reading the chip (as score's do) runs
/// once. Register accesses are not events: enabling a pending event in the
/// mask requests nothing until the next one.
fn requests_after_event(chip: &Cia8520) -> bool {
    chip.irq_active()
}

/// Whether this E-clock pulse makes a timer underflow, read from the state
/// before it. The chip emulation does not report underflows, and one that
/// repeats while its event is still pending leaves no other trace. This
/// mirrors the emulation's own counting rules, so it must follow them if
/// the crate changes; better still, the crate could report underflows.
fn timer_underflows_on_next_pulse(before: &Cia8520DiagnosticSnapshot) -> bool {
    let next_count = |counter: u16, latch: u16, force_load: bool| {
        if force_load { latch } else { counter }
    };
    let timer_a = before.timer_a_running
        && before.cra & CRA_INMODE == 0
        && next_count(
            before.timer_a,
            before.timer_a_latch,
            before.timer_a_force_load,
        ) == 0;
    // Timer B counting timer A's underflows only underflows on a pulse
    // where timer A does, which `timer_a` already reports.
    let timer_b = before.timer_b_running
        && before.crb & CRB_INMODE_MASK == CRB_INMODE_PHI2
        && next_count(
            before.timer_b,
            before.timer_b_latch,
            before.timer_b_force_load,
        ) == 0;
    timer_a || timer_b
}

/// One E-clock pulse; whether `chip` requests an interrupt.
fn pulse(chip: &mut Cia8520) -> bool {
    // Stopped timers cannot underflow; skip the snapshot.
    let underflows = (chip.timer_a_running() || chip.timer_b_running())
        && timer_underflows_on_next_pulse(&chip.diagnostic_snapshot());
    chip.phi2_pulse();
    underflows && requests_after_event(chip)
}

/// One time-of-day pulse; whether `chip` requests an interrupt for its
/// alarm.
fn count_time_of_day(chip: &mut Cia8520) -> bool {
    let counting = !chip.tod_halted();
    chip.tod_pulse();
    let alarm = counting && chip.tod_counter() == chip.tod_alarm();
    alarm && requests_after_event(chip)
}

/// CIA-A port A bit 1: high turns the LED, and its filter, off.
const LED_OFF: u8 = 1 << 1;

#[derive(Default)]
pub(crate) struct Cias {
    a: Cia8520,
    b: Cia8520,
    /// Colour clocks since the last E-clock pulse.
    e_clock_phase: u8,
    /// CIA-A port A bit 1 written low: the LED, and the audio filter wired
    /// to it, are on. Follows the written value whatever the data
    /// direction, as UADE's does; off at power-on.
    led_filter_on: bool,
}

impl Cias {
    fn chip_mut(&mut self, chip: CiaChip) -> &mut Cia8520 {
        match chip {
            CiaChip::A => &mut self.a,
            CiaChip::B => &mut self.b,
        }
    }

    /// One colour clock, in which the beam did `beam`: every fifth clock
    /// is an E-clock pulse; CIA-B's time of day counts lines and CIA-A's
    /// counts frames.
    pub(crate) fn advance(&mut self, beam: BeamEvent) -> CiaInterrupts {
        let timers = self.tick();
        let line = matches!(beam, BeamEvent::LineStart | BeamEvent::FrameStart);
        let frame = beam == BeamEvent::FrameStart;
        CiaInterrupts {
            ports: timers.ports | (frame && count_time_of_day(&mut self.a)),
            external: timers.external | (line && count_time_of_day(&mut self.b)),
        }
    }

    fn tick(&mut self) -> CiaInterrupts {
        self.e_clock_phase += 1;
        if self.e_clock_phase < COLOUR_CLOCKS_PER_E_CLOCK {
            return CiaInterrupts::default();
        }
        self.e_clock_phase = 0;
        CiaInterrupts {
            ports: pulse(&mut self.a),
            external: pulse(&mut self.b),
        }
    }

    // Where the chip emulation follows the 8520 data sheet but UAE does
    // not, these follow UAE: UADE's players were tested against it.

    pub(crate) fn read(&mut self, address: CiaAddress) -> u8 {
        let chip = self.chip_mut(address.chip);
        // The emulation freezes a timer's high byte from a low-byte read
        // until the high byte is read; UAE reads the live counter.
        let [timer_a_high, timer_a_low] = chip.timer_a().to_be_bytes();
        let [timer_b_high, timer_b_low] = chip.timer_b().to_be_bytes();
        match address.register {
            CiaRegister::TimerALow => timer_a_low,
            CiaRegister::TimerAHigh => timer_a_high,
            CiaRegister::TimerBLow => timer_b_low,
            CiaRegister::TimerBHigh => timer_b_high,
            register => chip.read(register.number()),
        }
    }

    pub(crate) fn led_filter_on(&self) -> bool {
        self.led_filter_on
    }

    pub(crate) fn set_led_filter_on(&mut self, on: bool) {
        self.led_filter_on = on;
    }

    pub(crate) fn write(&mut self, address: CiaAddress, value: u8) {
        if address.chip == CiaChip::A && address.register == CiaRegister::PortA {
            self.led_filter_on = value & LED_OFF == 0;
        }
        let chip = self.chip_mut(address.chip);
        chip.write(address.register.number(), value);
        // In one-shot mode a high-byte write reloads and starts the timer.
        // UAE does this even while running; the emulation only when stopped.
        // A force-load takes effect on the next pulse, as in UAE.
        let control = match address.register {
            CiaRegister::TimerAHigh => CiaRegister::ControlA,
            CiaRegister::TimerBHigh => CiaRegister::ControlB,
            _ => return,
        };
        let bits = chip.peek(control.number());
        if bits & CR_RUNMODE != 0 {
            chip.write(control.number(), bits | CR_START | CR_LOAD);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CiaRegister;

    // The match repeats the enum's numbers; this keeps them in step.
    #[test]
    fn every_register_number_but_b_decodes_to_itself() {
        for number in 0..=0xFF_u32 {
            let decoded = CiaRegister::decode(number).map(|r| u32::from(r.number()));
            let expected = (number <= 0xF && number != 0xB).then_some(number);
            assert_eq!(decoded, expected, "register {number:#x}");
        }
    }
}
