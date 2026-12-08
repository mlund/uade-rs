//! What happens to Paula's mix on its way out: the Amiga's low-pass
//! filters and UADE's panning, ported from C UADE (`audio.c` `filter`,
//! `effects.c` `pan`) so songs sound as they do there.

use crate::Machine;

/// The Amiga model whose output filters to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Filter {
    /// A fixed low-pass (about 5 kHz) on every sound, and the LED filter
    /// when the song turns it on. UADE's default.
    #[default]
    A500,
    /// Only the LED filter, when the song turns it on.
    A1200,
    /// Paula's output as it is.
    Off,
}

/// How far left and right are mixed into each other.
///
/// `0.0` keeps the Amiga's hard stereo (channels 0 and 3 left, 1 and 2
/// right), `1.0` is mono and `2.0` swaps the sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panning {
    /// Out of 256 per side, truncated as UADE truncates it.
    mix: i32,
}

impl Panning {
    /// The Amiga's own stereo.
    pub const HARD_STEREO: Self = Self { mix: 0 };

    /// UADE's default, 0.7: the sides keep about two thirds of themselves.
    pub const UADE_DEFAULT: Self = Self { mix: 89 };

    /// `amount` in `0.0..=2.0`; `None` outside it.
    #[must_use]
    pub fn new(amount: f32) -> Option<Self> {
        // As UADE: amount · 256 / 2, truncated.
        let mix = (amount * 128.0) as i32;
        (0.0..=2.0).contains(&amount).then_some(Self { mix })
    }

    /// The amount, as [`new`](Self::new) took it, to UADE's precision.
    #[must_use]
    pub fn amount(self) -> f32 {
        self.mix as f32 / 128.0
    }
}

impl Default for Panning {
    fn default() -> Self {
        Self::UADE_DEFAULT
    }
}

/// UADE's composite cut-offs, chosen so its one-pole stages approximate the
/// real circuits (A500 fixed filter, LED Butterworth); not the circuits'
/// own values.
const A500_FIRST_CUTOFF_HZ: f64 = 6200.0;
const A500_SECOND_CUTOFF_HZ: f64 = 20000.0;
const LED_CUTOFF_HZ: f64 = 7000.0;

/// Keeps decaying filter state out of subnormal floats, which are slow;
/// UADE's 1e-10 on its 16-bit scale. Far below the last bit of a sample.
const DENORMAL_OFFSET: f32 = 1e-10 / 32768.0;

/// One-pole low-pass weight for `cutoff_hz`: the new input's share of the
/// output, with the bilinear transform's warping undone so `cutoff_hz` is
/// the -3 dB point (UADE `rc_calculate_a0`).
fn one_pole_weight(cutoff_hz: f64) -> f32 {
    let rate = Machine::FRAMES_PER_SECOND;
    if cutoff_hz >= rate / 2.0 {
        return 1.0;
    }
    let omega = 2.0 * (std::f64::consts::PI * cutoff_hz / rate).tan();
    (1.0 / (1.0 + 1.0 / omega)) as f32
}

/// One one-pole low-pass step. `offset` is UADE's anti-denormal nudge,
/// given only to the first stage of a path; later stages inherit it.
fn low_pass(weight: f32, input: f32, state: &mut f32, offset: f32) -> f32 {
    *state = weight * input + (1.0 - weight) * *state + offset;
    *state
}

/// One side's filter memory.
#[derive(Debug, Clone, Copy, Default)]
struct FilterState {
    fixed: [f32; 2],
    led: [f32; 3],
}

/// A filter model with its stages' weights.
#[derive(Debug, Clone, Copy)]
struct FilterChain {
    model: Filter,
    fixed: [f32; 2],
    led: f32,
}

impl FilterChain {
    fn new(model: Filter) -> Self {
        Self {
            model,
            fixed: [
                one_pole_weight(A500_FIRST_CUTOFF_HZ),
                one_pole_weight(A500_SECOND_CUTOFF_HZ),
            ],
            led: one_pole_weight(LED_CUTOFF_HZ),
        }
    }

    /// UADE's `filter`: the model's fixed path, and the LED path after it,
    /// both always running so switching the LED does not click.
    fn run(self, input: f32, state: &mut FilterState, led_on: bool) -> f32 {
        let [first, second] = self.fixed;
        let [fixed_one, fixed_two] = &mut state.fixed;
        let (normal, led_offset) = match self.model {
            Filter::Off => return input,
            Filter::A500 => {
                let first_stage = low_pass(first, input, fixed_one, DENORMAL_OFFSET);
                (low_pass(second, first_stage, fixed_two, 0.0), 0.0)
            }
            // The LED path starts the chain.
            Filter::A1200 => (input, DENORMAL_OFFSET),
        };
        let [led_one, led_two, led_three] = &mut state.led;
        let led = low_pass(self.led, normal, led_one, led_offset);
        let led = low_pass(self.led, led, led_two, 0.0);
        let led = low_pass(self.led, led, led_three, 0.0);
        if led_on { led } else { normal }
    }
}

/// The filter and panning between Paula and the host, with their memory.
#[derive(Debug, Clone)]
pub(crate) struct OutputStage {
    chain: FilterChain,
    panning: Panning,
    sides: [FilterState; 2],
}

impl OutputStage {
    pub(crate) fn new(filter: Filter, panning: Panning) -> Self {
        Self {
            chain: FilterChain::new(filter),
            panning,
            sides: [FilterState::default(); 2],
        }
    }

    /// Paula's raw output, as [`Machine`] gives it unless told otherwise.
    pub(crate) fn raw() -> Self {
        Self::new(Filter::Off, Panning::HARD_STEREO)
    }

    /// Forget the past output, as at power-on.
    pub(crate) fn reset(&mut self) {
        self.sides = [FilterState::default(); 2];
    }

    /// One frame's levels (±1.0 full scale), filtered then panned.
    pub(crate) fn process(&mut self, left: f32, right: f32, led_on: bool) -> (f32, f32) {
        let [left_state, right_state] = &mut self.sides;
        let left = self.chain.run(left, left_state, led_on);
        let right = self.chain.run(right, right_state, led_on);
        // As UADE: each side moves `mix`/256 of the way to the other.
        let shift = (right - left) * self.panning.mix as f32 / 256.0;
        (left + shift, right - shift)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steady-state amplitude of a unit sine at `hz` through `stage`.
    fn gain(filter: Filter, led_on: bool, hz: f64) -> f64 {
        let mut stage = OutputStage::new(filter, Panning::HARD_STEREO);
        let step = 2.0 * std::f64::consts::PI * hz / Machine::FRAMES_PER_SECOND;
        let settle = 20_000;
        (0..settle + 4000)
            .map(|n| {
                let level = (step * f64::from(n)).sin() as f32;
                (n, stage.process(level, level, led_on).0)
            })
            .filter(|(n, _)| *n >= settle)
            .map(|(_, level)| f64::from(level.abs()))
            .fold(0.0, f64::max)
    }

    /// |H| of one bilinear-corrected one-pole low-pass at `hz`, from UADE's
    /// formula for the weight `a`: H(z) = a / (1 − (1 − a)·z⁻¹).
    fn one_pole(cutoff: f64, hz: f64) -> f64 {
        let rate = Machine::FRAMES_PER_SECOND;
        let warped = 2.0 * (std::f64::consts::PI * cutoff / rate).tan();
        let a = 1.0 / (1.0 + 1.0 / warped);
        let w = 2.0 * std::f64::consts::PI * hz / rate;
        let pole = 1.0 - a;
        a / (1.0 - 2.0 * pole * w.cos() + pole * pole).sqrt()
    }

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() < 0.01 * expected.max(0.01)
    }

    // F1: steady levels pass unchanged.
    #[test]
    fn filters_pass_steady_levels() {
        for (filter, led_on) in [
            (Filter::A500, false),
            (Filter::A500, true),
            (Filter::A1200, true),
        ] {
            let mut stage = OutputStage::new(filter, Panning::HARD_STEREO);
            let (left, right) =
                (0..5000).fold((0.0, 0.0), |_, _| stage.process(0.5, -0.25, led_on));
            assert!(
                (left - 0.5).abs() < 1e-4 && (right + 0.25).abs() < 1e-4,
                "{filter:?}"
            );
        }
    }

    // F2: the A500's fixed path is UADE's two stages; the LED adds three.
    #[test]
    fn filters_match_uade_responses() {
        for hz in [1000.0, 5000.0, 10_000.0] {
            let fixed = one_pole(6200.0, hz) * one_pole(20_000.0, hz);
            let led = one_pole(7000.0, hz).powi(3);
            assert!(close(gain(Filter::A500, false, hz), fixed), "{hz}");
            assert!(close(gain(Filter::A500, true, hz), fixed * led), "{hz}");
            assert!(close(gain(Filter::A1200, true, hz), led), "{hz}");
            assert!(close(gain(Filter::A1200, false, hz), 1.0), "{hz}");
        }
    }

    // F5: UADE's integer mix: at 0.7, `pan` = 89 of 256.
    #[test]
    fn panning_mixes_as_uade_does() {
        let mut stage = OutputStage::new(Filter::Off, Panning::UADE_DEFAULT);
        assert_eq!(
            stage.process(1.0, 0.0, false),
            (167.0 / 256.0, 89.0 / 256.0)
        );
        let mono = Panning::new(1.0).map(|panning| OutputStage::new(Filter::Off, panning));
        assert_eq!(
            mono.map(|mut stage| stage.process(1.0, 0.0, false)),
            Some((0.5, 0.5))
        );
        let swapped = Panning::new(2.0).map(|panning| OutputStage::new(Filter::Off, panning));
        assert_eq!(
            swapped.map(|mut stage| stage.process(1.0, 0.0, false)),
            Some((0.0, 1.0))
        );
        assert_eq!(Panning::new(0.7), Some(Panning::UADE_DEFAULT));
    }

    // F6
    #[test]
    fn panning_outside_range_is_refused() {
        for amount in [f32::NAN, -0.01, 2.01, f32::INFINITY] {
            assert_eq!(Panning::new(amount), None, "{amount}");
        }
        assert_eq!(Panning::new(0.0), Some(Panning::HARD_STEREO));
    }
}
