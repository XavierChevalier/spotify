use crate::pcm::CHANNELS;

/// Level under which nothing is touched.
const KNEE: f32 = 0.95;
/// Time for the reduction to fade by two thirds once the peak is over.
const RELEASE_SECONDS: f32 = 0.080;

/// Keeps the output within full scale without looking ahead.
///
/// The level follows peaks at once and falls slowly, and both channels get the same gain. A loud
/// passage is therefore turned down rather than distorted, and the stereo image does not move.
#[derive(Debug)]
pub struct Limiter {
    level: f32,
    release: f32,
}

impl Limiter {
    pub fn new(rate: u32) -> Self {
        Self { level: 0.0, release: (-1.0 / (RELEASE_SECONDS * rate as f32)).exp() }
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        let (frames, _) = samples.as_chunks_mut::<CHANNELS>();
        for frame in frames {
            let peak = frame[0].abs().max(frame[1].abs());
            self.level = peak.max(self.level * self.release);
            if self.level > KNEE {
                let gain = compress(self.level) / self.level;
                for sample in frame {
                    // The clamp only absorbs the rounding of the division above.
                    *sample = (*sample * gain).clamp(-1.0, 1.0);
                }
            }
        }
    }
}

/// Bends levels above the knee towards 1.0, which they never pass. No corner at the knee.
fn compress(level: f32) -> f32 {
    const ROOM: f32 = 1.0 - KNEE;
    1.0 - ROOM * (-(level - KNEE) / ROOM).exp()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::test_support::{peak, sine};

    proptest! {
        #[test]
        fn nothing_ever_exceeds_full_scale(
            loud in proptest::collection::vec(proptest::array::uniform2(-1.0e6_f32..1.0e6), 0..500),
            quiet in proptest::collection::vec(proptest::array::uniform2(-1.2_f32..1.2), 0..500),
        ) {
            let mut samples = [loud, quiet].concat().concat();
            Limiter::new(48_000).process(&mut samples);
            prop_assert!(peak(&samples) <= 1.0);
        }
    }

    #[test]
    fn ordinary_levels_pass_untouched() {
        let original = sine(440.0, 0.94, 4_410);
        let mut limited = original.clone();
        Limiter::new(44_100).process(&mut limited);
        assert_eq!(limited, original);
    }

    #[test]
    fn a_loud_tone_is_turned_down_rather_than_clipped() {
        let mut tone = sine(441.0, 2.0, 44_100);
        Limiter::new(44_100).process(&mut tone);
        // Once settled, the shape is still that of a sine: peak over RMS is √2.
        let settled = &tone[44_100..];
        let crest = peak(settled) / crate::test_support::rms(settled);
        assert!((crest - std::f32::consts::SQRT_2).abs() < 0.03, "{crest}");
    }

    #[test]
    fn the_level_comes_back_after_a_peak() {
        let mut limiter = Limiter::new(44_100);
        limiter.process(&mut sine(440.0, 4.0, 4_410));
        limiter.process(&mut vec![0.0; 44_100]);
        let original = sine(440.0, 0.9, 4_410);
        let mut limited = original.clone();
        limiter.process(&mut limited);
        assert_eq!(limited, original);
    }

    #[test]
    fn the_reduction_begins_gently() {
        let just_above = KNEE + 0.002;
        let mut frame = [just_above; 2];
        Limiter::new(44_100).process(&mut frame);
        assert!((just_above - frame[0]).abs() < 1e-4, "{}", frame[0]);
    }

    #[test]
    fn both_channels_are_reduced_together() {
        for [loud, soft] in [[0, 1], [1, 0]] {
            let mut frame = [0.0; 2];
            (frame[loud], frame[soft]) = (2.0, 0.5);
            Limiter::new(44_100).process(&mut frame);
            assert!((frame[loud] / frame[soft] - 4.0).abs() < 1e-4);
        }
    }
}
