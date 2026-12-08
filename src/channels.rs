// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Paula's four channels seen one by one, for meters, scopes and pitch
//! displays; the mix alone hides which channel plays what.

use crate::PAL_COLOUR_CLOCK_HZ;

/// Each channel's share of one output frame, before filter and panning.
///
/// Levels are on the mix's scale (±1.0 is full scale per side), so with no
/// filter and hard stereo the left side is `levels[0] + levels[3]` and the
/// right `levels[1] + levels[2]`; one channel reaches ±0.5.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct ChannelFrame {
    /// Channels 0 to 3.
    pub levels: [f32; 4],
}

/// One channel as Paula plays it now: an attached channel's period and
/// volume are the ones its modulator set, not the ones the guest wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChannelState {
    /// Colour clocks per sample byte.
    pub period: u16,
    /// `0..=64`; Paula plays anything above 64 at full volume.
    pub volume: u8,
    /// Whether the guest has the channel's DMA, and DMA as a whole, on.
    pub dma: bool,
    /// Whether ADKCON makes this channel a modulator, which Paula mutes;
    /// channel 3 is muted too, though it has no channel to drive.
    pub modulates: bool,
}

impl ChannelState {
    /// Sample bytes per second as programmed, for a pitch display; `None`
    /// for a channel not heard: DMA off, modulating, or at volume 0.
    /// Periods shorter than DMA can feed are not capped.
    #[must_use]
    pub fn frequency(&self) -> Option<f32> {
        // Paula reloads the period's full 16 bits; zero counts as 65,536.
        let period = match self.period {
            0 => 65_536.0,
            period => f64::from(period),
        };
        (self.dma && !self.modulates && self.volume != 0)
            .then(|| (PAL_COLOUR_CLOCK_HZ / period) as f32)
    }
}
