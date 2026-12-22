use std::f64::consts::PI;

use sillon_domain::{EQ_BANDS_HZ, EqualizerCurve};

use crate::pcm::CHANNELS;

const BANDS: usize = EQ_BANDS_HZ.len();
/// Width of a band. Wide enough for seven equal gains to give a level plateau.
const Q: f64 = 0.9;
/// Coefficients follow the sliders by steps of this many frames.
const STEP_FRAMES: usize = 32;
/// Speed of the sliders: 12 dB in about 40 ms.
const STEP_DB: f64 = 0.22;
/// Seven peaking filters in series. Costs nothing when flat.
#[derive(Debug)]
pub struct Equalizer {
    bands: [Band; BANDS],
}

impl Equalizer {
    pub fn new(rate: u32) -> Self {
        Self { bands: EQ_BANDS_HZ.map(|center| Band::new(f64::from(center), f64::from(rate))) }
    }

    /// The change is spread over a few milliseconds of audio, so it makes no click.
    pub fn set_curve(&mut self, curve: &EqualizerCurve) {
        let gains = if curve.is_flat() { [0.0; BANDS] } else { self.solve(curve) };
        for (band, gain) in self.bands.iter_mut().zip(gains) {
            band.target_db = gain;
        }
    }

    /// Forgets past audio and applies the pending change at once.
    pub fn reset(&mut self) {
        for band in &mut self.bands {
            band.reset();
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for band in &mut self.bands {
            for step in samples.chunks_mut(STEP_FRAMES * CHANNELS) {
                if band.is_idle() {
                    band.memory = Default::default();
                    break;
                }
                band.filter(step);
            }
        }
    }

    /// Gains to give the filters for the *sum* of the bands to match the curve at every center.
    ///
    /// Neighbors overlap: without this, seven sliders at +6 dB would add up to far more.
    fn solve(&self, curve: &EqualizerCurve) -> [f64; BANDS] {
        const ROUNDS: usize = 8;
        let wanted = curve.gains_db().map(f64::from);
        let mut gains = wanted;
        for _ in 0..ROUNDS {
            let mut error = wanted;
            for (at, error) in self.bands.iter().zip(&mut error) {
                *error -= self
                    .bands
                    .iter()
                    .zip(gains)
                    .map(|(band, gain)| band.response_db(gain, at.pitch))
                    .sum::<f64>();
            }
            for (gain, error) in gains.iter_mut().zip(error) {
                *gain += error;
            }
        }
        gains
    }
}

/// Peaking filter of the "Audio EQ Cookbook" (R. Bristow-Johnson), computed as a state variable
/// filter (A. Simper): it is the input plus a share of a band-pass. Unlike the direct forms, it
/// stays silent when its gain moves, even in the bass.
#[derive(Debug)]
struct Band {
    /// Center frequency, warped: `tan(π · center / rate)`.
    pitch: f64,
    gain_db: f64,
    target_db: f64,
    coefficients: Coefficients,
    memory: [[f64; 2]; CHANNELS],
}

#[derive(Clone, Copy, Debug)]
struct Coefficients {
    /// Share of the band-pass added to the input. Zero at 0 dB: the filter is then the identity.
    share: f64,
    a1: f64,
    a2: f64,
    a3: f64,
}

impl Coefficients {
    fn new(pitch: f64, gain_db: f64) -> Self {
        let amplitude = amplitude(gain_db);
        let damping = 1.0 / (Q * amplitude);
        let a1 = 1.0 / (1.0 + pitch * (pitch + damping));
        Self {
            share: damping * (amplitude * amplitude - 1.0),
            a1,
            a2: pitch * a1,
            a3: pitch * pitch * a1,
        }
    }

    fn zip(self, other: Self, combine: impl Fn(f64, f64) -> f64) -> Self {
        Self {
            share: combine(self.share, other.share),
            a1: combine(self.a1, other.a1),
            a2: combine(self.a2, other.a2),
            a3: combine(self.a3, other.a3),
        }
    }
}

impl Band {
    fn new(center: f64, rate: f64) -> Self {
        let pitch = (PI * center / rate).tan();
        Self {
            pitch,
            gain_db: 0.0,
            target_db: 0.0,
            coefficients: Coefficients::new(pitch, 0.0),
            memory: Default::default(),
        }
    }

    fn reset(&mut self) {
        self.gain_db = self.target_db;
        self.coefficients = Coefficients::new(self.pitch, self.gain_db);
        self.memory = Default::default();
    }

    #[allow(clippy::float_cmp)] // `filter` assigns the target itself when it gets there.
    fn is_idle(&self) -> bool {
        self.gain_db == 0.0 && self.target_db == 0.0
    }

    /// Filters a few frames, moving the gain one step closer to its target.
    #[allow(clippy::float_cmp)]
    fn filter(&mut self, samples: &mut [f32]) {
        let (frames, _) = samples.as_chunks_mut::<CHANNELS>();
        let mut now = self.coefficients;
        if self.gain_db != self.target_db {
            let distance = self.target_db - self.gain_db;
            self.gain_db = if distance.abs() <= STEP_DB {
                self.target_db
            } else {
                self.gain_db + STEP_DB.copysign(distance)
            };
            self.coefficients = Coefficients::new(self.pitch, self.gain_db);
        }
        let step = self.coefficients.zip(now, |to, from| (to - from) / frames.len() as f64);
        for frame in frames {
            now = now.zip(step, |value, step| value + step);
            for (sample, [m1, m2]) in frame.iter_mut().zip(&mut self.memory) {
                let input = f64::from(*sample);
                let rest = input - *m2;
                let band = now.a1 * *m1 + now.a2 * rest;
                let low = *m2 + now.a2 * *m1 + now.a3 * rest;
                *m1 = 2.0 * band - *m1;
                *m2 = 2.0 * low - *m2;
                *sample = (input + now.share * band) as f32;
            }
        }
    }

    /// Gain at another (warped) frequency if this band was set to `gain_db`.
    fn response_db(&self, gain_db: f64, pitch: f64) -> f64 {
        let amplitude = amplitude(gain_db);
        let ratio = pitch / self.pitch;
        let detuning = (1.0 - ratio * ratio).powi(2);
        let boosted = detuning + (ratio * amplitude / Q).powi(2);
        let damped = detuning + (ratio / (amplitude * Q)).powi(2);
        10.0 * (boosted / damped).log10()
    }
}

fn amplitude(gain_db: f64) -> f64 {
    10_f64.powf(gain_db / 40.0)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use sillon_domain::EqPreset;

    use super::*;
    use crate::test_support::{left, rms, sine_at};

    const RATE: u32 = 44_100;

    /// Gain of a steady tone going through the equalizer, in dB.
    fn measured_db(equalizer: &mut Equalizer, frequency: f32) -> f32 {
        equalizer.reset();
        let input = sine_at(RATE, frequency, 0.1, RATE as usize);
        let mut output = input.clone();
        equalizer.process(&mut output);
        let settled = RATE as usize; // The second half: the first one contains the transient.
        20.0 * (rms(&output[settled..]) / rms(&input[settled..])).log10()
    }

    #[test]
    fn every_preset_gives_the_requested_gain_at_band_centers() {
        for preset in EqPreset::ALL {
            let mut equalizer = Equalizer::new(RATE);
            equalizer.set_curve(&preset.curve());
            for (center, wanted) in EQ_BANDS_HZ.into_iter().zip(preset.curve().gains_db()) {
                let measured = measured_db(&mut equalizer, center);
                assert!((measured - wanted).abs() < 1.0, "{preset:?} {center} Hz: {measured} dB");
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        #[test]
        fn any_curve_is_matched_within_one_decibel(gains in proptest::array::uniform7(-12.0_f32..12.0)) {
            let mut equalizer = Equalizer::new(RATE);
            equalizer.set_curve(&EqualizerCurve::new(gains));
            for (center, wanted) in EQ_BANDS_HZ.into_iter().zip(gains) {
                let measured = measured_db(&mut equalizer, center);
                prop_assert!((measured - wanted).abs() < 1.0, "{} Hz: {} dB", center, measured);
            }
        }
    }

    #[test]
    fn a_flat_curve_does_not_touch_the_samples() {
        let input = sine_at(RATE, 1_000.0, 0.8, 4_410);
        let mut output = input.clone();
        let mut equalizer = Equalizer::new(RATE);
        equalizer.set_curve(&EqualizerCurve::flat());
        equalizer.process(&mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn going_back_to_flat_ends_up_not_touching_the_samples() {
        let mut equalizer = Equalizer::new(RATE);
        equalizer.set_curve(&EqPreset::Bass.curve());
        equalizer.process(&mut sine_at(RATE, 100.0, 0.5, 4_410));
        equalizer.set_curve(&EqualizerCurve::flat());
        equalizer.process(&mut sine_at(RATE, 100.0, 0.5, 44_100));
        let input = sine_at(RATE, 1_000.0, 0.8, 44_100);
        let mut output = input.clone();
        equalizer.process(&mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn moving_a_slider_makes_no_click() {
        // A click is a sudden change of slope: a second difference beyond that of the tone itself.
        let roughness = |samples: &[f32]| {
            left(samples)
                .windows(3)
                .fold(0.0_f32, |max, w| max.max((w[2] - 2.0 * w[1] + w[0]).abs()))
        };
        let mut equalizer = Equalizer::new(RATE);
        let mut samples = sine_at(RATE, 160.0, 0.2, RATE as usize);
        let (before, after) = samples.split_at_mut(RATE as usize);
        equalizer.process(before);
        equalizer.set_curve(&EqualizerCurve::new([12.0; 7]));
        equalizer.process(after);
        let steady = roughness(&after[RATE as usize / 2..]);
        assert!(roughness(&samples) < 2.0 * steady, "{} vs {steady}", roughness(&samples));
    }

    #[test]
    fn channels_do_not_leak_into_each_other() {
        let mut equalizer = Equalizer::new(RATE);
        equalizer.set_curve(&EqPreset::Electronic.curve());
        let mut samples = sine_at(RATE, 1_000.0, 0.5, 4_410);
        samples.iter_mut().skip(1).step_by(2).for_each(|right| *right = 0.0);
        equalizer.process(&mut samples);
        assert!(samples.iter().skip(1).step_by(2).all(|right| *right == 0.0));
    }
}
