//! Last stage before the output: the rate of the device, and never above full scale.

use sillon_application::ports::PortResult;

use crate::{dsp::Limiter, pcm::MIX_RATE, resample::Resampler};

#[derive(Debug)]
pub struct Master {
    /// `None` when the device works at [`MIX_RATE`].
    resampler: Option<Resampler>,
    limiter: Limiter,
}

impl Master {
    pub fn new(output_rate: u32) -> PortResult<Self> {
        let resampler = match output_rate {
            MIX_RATE => None,
            rate => Some(Resampler::new(MIX_RATE, rate)?),
        };
        Ok(Self { resampler, limiter: Limiter::new(output_rate) })
    }

    /// Appends to `out` what `mixed` becomes. A few frames may be held back until the next call.
    pub fn process(&mut self, mixed: &[f32], out: &mut Vec<f32>) {
        let start = out.len();
        match &mut self.resampler {
            Some(resampler) => resampler.process(mixed, out),
            None => out.extend_from_slice(mixed),
        }
        self.limiter.process(&mut out[start..]);
    }

    /// Appends the frames held back: nothing follows.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let start = out.len();
        if let Some(resampler) = &mut self.resampler {
            resampler.finish(out);
        }
        self.limiter.process(&mut out[start..]);
    }

    /// Forgets past audio: what follows has nothing to do with it.
    pub fn reset(&mut self) {
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        self.limiter.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pcm::CHANNELS,
        test_support::{max_difference, peak, sine, sine_at},
    };

    #[test]
    fn at_the_mixing_rate_ordinary_audio_passes_untouched() {
        let tone = sine(440.0, 0.8, 5_000);
        let mut master = Master::new(MIX_RATE).unwrap();
        let mut out = Vec::new();
        master.process(&tone, &mut out);
        master.finish(&mut out);
        assert_eq!(out, tone);
    }

    #[test]
    fn at_another_rate_the_length_and_the_level_are_kept() {
        let mut master = Master::new(48_000).unwrap();
        let mut out = Vec::new();
        for block in sine(440.0, 0.8, 44_100).chunks(512 * CHANNELS) {
            master.process(block, &mut out);
        }
        master.finish(&mut out);
        assert_eq!(out.len(), 48_000 * CHANNELS);
        let expected = sine_at(48_000, 440.0, 0.8, 48_000);
        assert!(max_difference(&out[4_000..90_000], &expected[4_000..90_000]) < 1e-3);
    }

    #[test]
    fn a_mix_too_loud_is_brought_back_within_full_scale() {
        for rate in [44_100, 48_000] {
            let mut master = Master::new(rate).unwrap();
            let mut out = Vec::new();
            master.process(&sine(440.0, 3.0, 44_100), &mut out);
            master.finish(&mut out);
            assert!(peak(&out) <= 1.0 && peak(&out) > 0.9);
        }
    }
}
