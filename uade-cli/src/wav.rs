// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! 16-bit stereo PCM WAV, written by hand: a 44-byte header and the frames.

use std::io::{self, Seek, SeekFrom, Write};

use uade_core::StereoFrame;

const CHANNELS: u16 = 2;
const BYTES_PER_SAMPLE: u16 = 2;
const BYTES_PER_FRAME: u32 = (CHANNELS * BYTES_PER_SAMPLE) as u32;
/// Header bytes counted in the RIFF size besides the data.
const HEADER_AFTER_RIFF_SIZE: u32 = 36;
const PCM: u16 = 1;

/// The header for `frames` frames at `rate` frames per second.
pub(crate) fn header(rate: u32, frames: u32) -> [u8; 44] {
    let data_bytes = frames.saturating_mul(BYTES_PER_FRAME);
    let mut header = [0; 44];
    let fields: [&[u8]; 13] = [
        b"RIFF",
        &(HEADER_AFTER_RIFF_SIZE.saturating_add(data_bytes)).to_le_bytes(),
        b"WAVE",
        b"fmt ",
        &16_u32.to_le_bytes(),
        &PCM.to_le_bytes(),
        &CHANNELS.to_le_bytes(),
        &rate.to_le_bytes(),
        &(rate.saturating_mul(BYTES_PER_FRAME)).to_le_bytes(),
        &(CHANNELS * BYTES_PER_SAMPLE).to_le_bytes(),
        &(BYTES_PER_SAMPLE * 8).to_le_bytes(),
        b"data",
        &data_bytes.to_le_bytes(),
    ];
    let mut at = 0;
    for field in fields {
        if let Some(slot) = header.get_mut(at..at + field.len()) {
            slot.copy_from_slice(field);
        }
        at += field.len();
    }
    header
}

/// Most frames a WAV file's 32-bit sizes can describe.
const MAX_FRAMES: u32 = (u32::MAX - HEADER_AFTER_RIFF_SIZE) / BYTES_PER_FRAME;

/// Writes frames as they come; the header's sizes are filled in by
/// [`finish`](Self::finish).
pub(crate) struct Writer<W: Write + Seek> {
    out: W,
    rate: u32,
    frames: u32,
}

impl<W: Write + Seek> Writer<W> {
    pub(crate) fn new(mut out: W, rate: u32) -> io::Result<Self> {
        out.write_all(&header(rate, 0))?;
        Ok(Self {
            out,
            rate,
            frames: 0,
        })
    }

    pub(crate) fn push(&mut self, frames: &[StereoFrame]) -> io::Result<()> {
        self.frames = u32::try_from(frames.len())
            .ok()
            .and_then(|count| self.frames.checked_add(count))
            .filter(|total| *total <= MAX_FRAMES)
            .ok_or_else(|| io::Error::other("too long for a WAV file"))?;
        for frame in frames {
            self.out.write_all(&frame.left.to_le_bytes())?;
            self.out.write_all(&frame.right.to_le_bytes())?;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&header(self.rate, self.frames))?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_describes_16_bit_stereo() {
        let header = header(44_336, 10);
        assert_eq!(&header[0..4], b"RIFF");
        assert_eq!(header[4..8], (36_u32 + 40).to_le_bytes());
        assert_eq!(&header[8..16], b"WAVEfmt ");
        assert_eq!(header[22..24], 2_u16.to_le_bytes());
        assert_eq!(header[24..28], 44_336_u32.to_le_bytes());
        assert_eq!(header[28..32], (44_336_u32 * 4).to_le_bytes());
        assert_eq!(header[32..34], 4_u16.to_le_bytes());
        assert_eq!(header[34..36], 16_u16.to_le_bytes());
        assert_eq!(&header[36..40], b"data");
        assert_eq!(header[40..44], 40_u32.to_le_bytes());
    }

    #[test]
    fn frames_follow_left_then_right() -> io::Result<()> {
        let mut out = io::Cursor::new(Vec::new());
        let mut writer = Writer::new(&mut out, 8)?;
        writer.push(&[StereoFrame { left: 1, right: -2 }])?;
        writer.push(&[StereoFrame { left: 3, right: 4 }])?;
        writer.finish()?;
        let out = out.into_inner();
        assert_eq!(out[..44], header(8, 2));
        assert_eq!(out[44..], [1, 0, 0xFE, 0xFF, 3, 0, 4, 0]);
        Ok(())
    }

    #[test]
    fn files_too_long_for_wav_are_refused() -> io::Result<()> {
        let mut writer = Writer::new(io::Cursor::new(Vec::new()), 8)?;
        writer.frames = MAX_FRAMES;
        assert!(writer.push(&[StereoFrame::default()]).is_err());
        Ok(())
    }
}
