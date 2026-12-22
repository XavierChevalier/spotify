/// Time a gain takes to go from silence to full scale. Shorter clicks, longer feels sluggish.
const FULL_SWING_SECONDS: f32 = 0.020;

/// A gain that moves at a constant speed, so that no change is ever heard as a click.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    value: f32,
    target: f32,
    step: f32,
}

impl Ramp {
    pub fn new(value: f32, rate: u32) -> Self {
        Self { value, target: value, step: 1.0 / (FULL_SWING_SECONDS * rate as f32) }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Goes to `value` at once. Only for moments when nothing is heard.
    pub fn jump_to(&mut self, value: f32) {
        self.value = value;
        self.target = value;
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    #[allow(clippy::float_cmp)] // `advance` assigns the target itself when it gets there.
    pub fn is_settled(&self) -> bool {
        self.value == self.target
    }

    /// Frames until the target is reached.
    pub fn frames_to_target(&self) -> usize {
        ((self.target - self.value).abs() / self.step).ceil() as usize
    }

    /// Moves one frame forward and returns the gain for that frame.
    pub fn advance(&mut self) -> f32 {
        let distance = self.target - self.value;
        self.value = if distance.abs() <= self.step {
            self.target
        } else {
            self.value + self.step.copysign(distance)
        };
        self.value
    }

    /// Applies the gain to interleaved stereo samples.
    pub fn apply(&mut self, samples: &mut [f32]) {
        let (frames, _) = samples.as_chunks_mut::<{ crate::pcm::CHANNELS }>();
        for frame in frames {
            let gain = self.advance();
            for sample in frame {
                *sample *= gain;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_swing_takes_twenty_milliseconds() {
        let mut ramp = Ramp::new(1.0, 48_000);
        ramp.set_target(0.0);
        let frames = (1..10_000).find(|_| ramp.advance() == 0.0).unwrap();
        assert!((959..=961).contains(&frames), "{frames} frames");
        assert!(ramp.is_settled());
    }

    #[test]
    fn a_change_of_mind_continues_from_the_current_gain() {
        let mut ramp = Ramp::new(1.0, 48_000);
        ramp.set_target(0.0);
        let mut previous = 1.0;
        for frame in 0..2_000 {
            if frame == 500 {
                ramp.set_target(1.0);
            }
            let gain = ramp.advance();
            assert!((gain - previous).abs() < 0.0011, "jump at {frame}");
            previous = gain;
        }
        assert_eq!(previous, 1.0);
    }
}
