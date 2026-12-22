//! Equalizer settings (the filtering itself lives in the audio crate).

use serde::{Deserialize, Serialize};

/// Center frequency of each band.
pub const EQ_BANDS_HZ: [f32; 7] = [63.0, 160.0, 400.0, 1_000.0, 2_500.0, 6_300.0, 14_000.0];

/// Gains are limited to ± this value.
pub const EQ_MAX_GAIN_DB: f32 = 12.0;

/// Gain of each band of [`EQ_BANDS_HZ`], in dB, always finite and within ±[`EQ_MAX_GAIN_DB`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 7]", into = "[f32; 7]")]
pub struct EqualizerCurve([f32; 7]);

impl EqualizerCurve {
    pub fn new(gains_db: [f32; 7]) -> Self {
        Self(gains_db.map(sanitize))
    }

    pub const fn flat() -> Self {
        Self([0.0; 7])
    }

    pub const fn gains_db(&self) -> [f32; 7] {
        self.0
    }

    pub fn is_flat(&self) -> bool {
        self.0.iter().all(|gain| gain.abs() < 0.05)
    }

    /// Copy with one band changed. Unknown bands are ignored.
    #[must_use]
    pub fn with_band(mut self, band: usize, gain_db: f32) -> Self {
        if let Some(gain) = self.0.get_mut(band) {
            *gain = sanitize(gain_db);
        }
        self
    }
}

impl From<[f32; 7]> for EqualizerCurve {
    fn from(gains: [f32; 7]) -> Self {
        Self::new(gains)
    }
}

impl From<EqualizerCurve> for [f32; 7] {
    fn from(curve: EqualizerCurve) -> Self {
        curve.0
    }
}

fn sanitize(gain: f32) -> f32 {
    if gain.is_finite() { gain.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB) } else { 0.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EqPreset {
    Flat,
    Bass,
    Treble,
    Voice,
    Acoustic,
    Electronic,
    Night,
}

impl EqPreset {
    pub const ALL: [Self; 7] = [
        Self::Flat,
        Self::Bass,
        Self::Treble,
        Self::Voice,
        Self::Acoustic,
        Self::Electronic,
        Self::Night,
    ];

    pub const fn curve(self) -> EqualizerCurve {
        EqualizerCurve(match self {
            Self::Flat => [0.0; 7],
            Self::Bass => [6.0, 5.0, 2.0, 0.0, 0.0, 0.0, 0.0],
            Self::Treble => [0.0, 0.0, 0.0, 0.0, 2.0, 4.5, 6.0],
            Self::Voice => [-3.0, -1.5, 1.0, 3.5, 3.5, 1.5, -1.0],
            Self::Acoustic => [3.0, 2.5, 1.0, 1.0, 2.0, 2.5, 2.0],
            Self::Electronic => [5.0, 3.5, 0.0, -1.5, 1.0, 3.0, 4.5],
            Self::Night => [-6.0, -3.0, 0.0, 2.0, 2.0, 0.0, -3.0],
        })
    }

    /// The preset whose curve is exactly `curve`, if any.
    pub fn matching(curve: &EqualizerCurve) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.curve() == *curve)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_are_clamped_and_never_nan() {
        let curve = EqualizerCurve::new([99.0, -99.0, f32::NAN, f32::INFINITY, 1.0, 0.0, -1.0]);
        assert_eq!(curve.gains_db(), [12.0, -12.0, 0.0, 0.0, 1.0, 0.0, -1.0]);
    }

    #[test]
    fn with_band_changes_one_band_and_ignores_unknown_ones() {
        let curve = EqualizerCurve::flat().with_band(2, 3.0).with_band(7, 3.0);
        assert_eq!(curve.gains_db(), [0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn presets_are_recognized_from_their_curve() {
        for preset in EqPreset::ALL {
            assert_eq!(EqPreset::matching(&preset.curve()), Some(preset));
        }
        assert_eq!(EqPreset::matching(&EqualizerCurve::flat().with_band(0, 0.7)), None);
    }

    #[test]
    fn stored_curves_are_sanitized_when_read_back() {
        let curve: EqualizerCurve = serde_json::from_str("[50,0,0,0,0,0,0]").unwrap();
        assert_eq!(curve.gains_db()[0], 12.0);
    }
}
