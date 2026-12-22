//! A calm background color taken from an artwork.

use slint::{Color, Rgba8Pixel};

const NEUTRAL: [f32; 3] = [58.0, 42.0, 63.0];
/// Bright enough to be told from the page, dark enough for white text.
const TARGET_LUMINANCE: f32 = 58.0;

/// Averages the pixels, saturated ones counting more, then brings the result to a fixed
/// luminance. White text on it always has a contrast above 7:1 (see the property test).
pub fn of(pixels: &[Rgba8Pixel]) -> Color {
    let mut sum = [0.0_f32; 3];
    let mut total = 0.0_f32;
    // One pixel in seven is plenty, and seven rarely divides the width: no column is favored.
    for pixel in pixels.iter().step_by(7) {
        let rgb = [f32::from(pixel.r), f32::from(pixel.g), f32::from(pixel.b)];
        let brightest = rgb.iter().copied().fold(0.0, f32::max);
        let darkest = rgb.iter().copied().fold(255.0, f32::min);
        let saturation = if brightest > 0.0 { (brightest - darkest) / brightest } else { 0.0 };
        // Near black says nothing about the color of an artwork.
        let weight =
            (0.05 + saturation * saturation) * (brightest / 255.0) * f32::from(pixel.a) / 255.0;
        for (sum, channel) in sum.iter_mut().zip(rgb) {
            *sum += channel * weight;
        }
        total += weight;
    }
    let mean = if total > 0.5 { sum.map(|channel| channel / total) } else { NEUTRAL };
    let luminance = luminance(mean).max(1.0);
    let [r, g, b] = mean.map(|channel| to_channel(channel * TARGET_LUMINANCE / luminance));
    Color::from_rgb_u8(r, g, b)
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped.
fn to_channel(value: f32) -> u8 {
    value.round().clamp(0.0, 150.0) as u8
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn flat(r: u8, g: u8, b: u8, count: usize) -> Vec<Rgba8Pixel> {
        vec![Rgba8Pixel { r, g, b, a: 255 }; count]
    }

    fn relative_luminance(color: Color) -> f64 {
        let linear = |channel: u8| {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(color.red())
            + 0.7152 * linear(color.green())
            + 0.0722 * linear(color.blue())
    }

    #[test]
    fn keeps_the_hue_of_a_colored_artwork() {
        let tint = of(&flat(20, 60, 220, 700));
        assert!(tint.blue() > tint.green() && tint.green() > tint.red(), "{tint:?}");
    }

    #[test]
    fn a_small_vivid_area_wins_over_a_large_gray_one() {
        let mut pixels = flat(128, 128, 128, 5_600);
        pixels.extend(flat(230, 40, 40, 1_400));
        let tint = of(&pixels);
        assert!(tint.red() > tint.green() + 15, "{tint:?}");
    }

    #[test]
    fn an_empty_or_black_artwork_gives_the_neutral_tint() {
        assert_eq!(of(&[]), of(&flat(0, 0, 0, 700)));
    }

    proptest! {
        #[test]
        fn white_text_stays_readable_on_any_tint(pixel in any::<[u8; 3]>()) {
            let [r, g, b] = pixel;
            let tint = of(&flat(r, g, b, 70));
            let contrast = 1.05 / (relative_luminance(tint) + 0.05);
            prop_assert!(contrast >= 7.0, "{tint:?}: {contrast}");
        }
    }
}
