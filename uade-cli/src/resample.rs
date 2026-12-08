// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Linear resampling from the machine's rate to the sound card's. Paula's
//! output is already averaged per frame, so linear interpolation is enough
//! for listening. A sinc resampler is a possible later step.

/// A stereo frame as the sound card gets it, each side in `-1.0..=1.0`.
pub(crate) type Frame = [f32; 2];

/// Converts a stream of frames from one rate to another; how the input is
/// split into calls does not change the output.
pub(crate) struct Resampler {
    /// Input frames per output frame.
    step: f64,
    /// Where the next output frame falls, in input frames after `previous`.
    position: f64,
    /// The last input frame seen; silence before the first.
    previous: Frame,
}

impl Resampler {
    pub(crate) fn new(input_rate: f64, output_rate: f64) -> Self {
        Self {
            step: input_rate / output_rate,
            position: 0.0,
            previous: [0.0; 2],
        }
    }

    /// Appends to `output` every output frame that falls before the end
    /// of `input`.
    pub(crate) fn push(&mut self, input: &[Frame], output: &mut Vec<Frame>) {
        for next in input {
            while self.position < 1.0 {
                let weight = self.position as f32;
                let mut frame = [0.0; 2];
                for ((level, before), after) in frame.iter_mut().zip(self.previous).zip(next) {
                    *level = before + (after - before) * weight;
                }
                output.push(frame);
                self.position += self.step;
            }
            self.position -= 1.0;
            self.previous = *next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resample(input: &[Frame], chunk: usize) -> Vec<Frame> {
        let mut resampler = Resampler::new(44_336.19, 48_000.0);
        let mut output = Vec::new();
        for piece in input.chunks(chunk) {
            resampler.push(piece, &mut output);
        }
        output
    }

    #[test]
    fn constant_signal_stays_constant() {
        let input = vec![[0.5, -0.25]; 1000];
        // Past the first frame, which rises from silence.
        let output = resample(&input, 1000);
        assert!(output.iter().skip(2).all(|frame| *frame == [0.5, -0.25]));
    }

    #[test]
    fn length_follows_the_rate_ratio() {
        let output = resample(&vec![[0.0; 2]; 44_336], 512);
        let expected = 44_336.0 * 48_000.0 / 44_336.19;
        assert!(
            (output.len() as f64 - expected).abs() <= 1.0,
            "{}",
            output.len()
        );
    }

    #[test]
    fn interpolates_between_frames() {
        let mut resampler = Resampler::new(1.0, 2.0);
        let mut output = Vec::new();
        resampler.push(&[[1.0, 1.0], [0.0, -1.0]], &mut output);
        assert_eq!(output, vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0], [0.5, 0.0]]);
    }

    #[test]
    fn chunking_does_not_change_the_output() {
        let input: Vec<Frame> = (0..997)
            .map(|i| [(i as f32).sin(), (i as f32).cos()])
            .collect();
        let whole = resample(&input, input.len());
        for chunk in [1, 7, 64, 333] {
            assert_eq!(resample(&input, chunk), whole);
        }
    }
}
