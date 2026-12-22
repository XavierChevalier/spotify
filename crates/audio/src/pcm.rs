//! Sample format shared by the whole crate: interleaved stereo `f32`, full scale at ±1.0.

use std::time::Duration;

pub const CHANNELS: usize = 2;

/// Rate at which tracks are mixed.
///
/// Streaming catalogs are mastered at 44.1 kHz. Mixing at that rate means such tracks are joined
/// before any conversion, which is what makes a gapless join exact on a 48 kHz phone: resampling
/// each track on its own would leave a filter edge on both sides of the joint.
pub const MIX_RATE: u32 = 44_100;

/// Number of frames closest to `duration`.
pub fn frames_in(duration: Duration, rate: u32) -> u64 {
    let nanos = duration.as_nanos() * u128::from(rate) + 500_000_000;
    u64::try_from(nanos / 1_000_000_000).unwrap_or(u64::MAX)
}

pub fn duration_of(frames: u64, rate: u32) -> Duration {
    let nanos = u128::from(frames) * 1_000_000_000 / u128::from(rate.max(1));
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// Number of frames covering the same time at another rate, rounded up.
pub fn convert_frames(frames: u64, from: u32, to: u32) -> u64 {
    let converted = (u128::from(frames) * u128::from(to)).div_ceil(u128::from(from.max(1)));
    u64::try_from(converted).unwrap_or(u64::MAX)
}

pub fn db_to_gain(db: f32) -> f32 {
    10_f32.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn frames_survive_a_round_trip_through_durations(frames in 0_u64..10_000_000_000) {
            for rate in [44_100, 48_000, 96_000] {
                prop_assert_eq!(frames_in(duration_of(frames, rate), rate), frames);
            }
        }
    }

    #[test]
    fn converted_lengths_are_rounded_up() {
        assert_eq!(convert_frames(147, 44_100, 48_000), 160);
        assert_eq!(convert_frames(1, 44_100, 48_000), 2);
        assert_eq!(convert_frames(0, 44_100, 48_000), 0);
    }

    #[test]
    fn six_decibels_double_the_amplitude() {
        assert!((db_to_gain(6.0206) - 2.0).abs() < 1e-4);
        assert_eq!(db_to_gain(0.0), 1.0);
    }
}
