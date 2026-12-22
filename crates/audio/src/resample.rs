//! Streaming sample rate conversion.

use rubato::{
    Fft, FixedSync, Resampler as _, WindowFunction, audioadapter_buffers::direct::InterleavedSlice,
};
use sillon_application::ports::{PortError, PortResult};

use crate::pcm::{CHANNELS, convert_frames};

/// Least number of frames converted at a time. Longer blocks filter better but hold back more
/// audio.
const BLOCK_FRAMES: u32 = 1_024;

/// Converts interleaved stereo from one rate to another.
///
/// The delay of the filter is hidden: output frame `n` is the input at the same instant, and the
/// whole output covers exactly the same time as the whole input.
pub struct Resampler {
    inner: Fft<f32>,
    from: u32,
    to: u32,
    /// Input that does not fill a block yet.
    pending: Vec<f32>,
    /// Frames of filter delay still to be dropped from the output.
    delay_left: usize,
    consumed: u64,
    produced: u64,
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Resampler({} Hz to {} Hz)", self.from, self.to)
    }
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> PortResult<Self> {
        let invalid = |reason: &str| PortError::Protocol(format!("cannot convert audio: {reason}"));
        if from == 0 || to == 0 {
            return Err(invalid("a rate of zero"));
        }
        // The filter delays by half a block: with an even number of units, that is a whole number
        // of frames on both sides, and the output is aligned to the sample.
        let unit = from / greatest_common_divisor(from, to);
        let block = unit * BLOCK_FRAMES.div_ceil(unit).next_multiple_of(2);
        let inner = Fft::new_custom(
            from as usize,
            to as usize,
            block as usize,
            1,
            CHANNELS,
            WindowFunction::BlackmanHarris2,
            FixedSync::Both,
        )
        .map_err(|error| invalid(&error.to_string()))?;
        let delay_left = inner.output_delay();
        Ok(Self { inner, from, to, pending: Vec::new(), delay_left, consumed: 0, produced: 0 })
    }

    /// Forgets everything, as if just created.
    pub fn reset(&mut self) {
        self.inner.reset();
        self.pending.clear();
        self.delay_left = self.inner.output_delay();
        self.consumed = 0;
        self.produced = 0;
    }

    /// Converts `input` and appends what is ready to `out`. The rest comes with the next calls.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.consumed += (input.len() / CHANNELS) as u64;
        self.pending.extend_from_slice(input);
        self.convert_pending(out);
    }

    /// Appends the end of the stream, then resets.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let total = convert_frames(self.consumed, self.from, self.to);
        while self.produced < total {
            let block = self.inner.input_frames_next() * CHANNELS;
            self.pending.resize(block, 0.0);
            self.convert_pending(out);
            if let Some(excess) = self.produced.checked_sub(total) {
                out.truncate(out.len() - excess as usize * CHANNELS);
            }
        }
        self.reset();
    }

    fn convert_pending(&mut self, out: &mut Vec<f32>) {
        let block_in = self.inner.input_frames_next();
        let block_out = self.inner.output_frames_next();
        let mut used = 0;
        while self.pending.len() - used >= block_in * CHANNELS {
            let start = out.len();
            out.resize(start + block_out * CHANNELS, 0.0);
            if let Err(error) = self.convert_block(used, block_in, block_out, &mut out[start..]) {
                // Cannot happen: the sizes are those the converter asked for. Silence is the
                // safest thing to play if it ever did.
                log::error!("sample rate conversion failed: {error}");
            }
            let dropped = self.delay_left.min(block_out);
            out.drain(start..start + dropped * CHANNELS);
            self.delay_left -= dropped;
            self.produced += (block_out - dropped) as u64;
            used += block_in * CHANNELS;
        }
        self.pending.drain(..used);
    }

    fn convert_block(
        &mut self,
        offset: usize,
        block_in: usize,
        block_out: usize,
        out: &mut [f32],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let input = InterleavedSlice::new(&self.pending[offset..], CHANNELS, block_in)?;
        let mut output = InterleavedSlice::new_mut(out, CHANNELS, block_out)?;
        self.inner.process_into_buffer(&input, &mut output, None)?;
        Ok(())
    }
}

fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { greatest_common_divisor(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{max_difference, sine_at};

    fn convert(input: &[f32], from: u32, to: u32, piece_frames: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(from, to).unwrap();
        let mut out = Vec::new();
        for piece in input.chunks(piece_frames * CHANNELS) {
            resampler.process(piece, &mut out);
        }
        resampler.finish(&mut out);
        out
    }

    #[test]
    fn a_tone_keeps_its_pitch_level_and_timing() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (44_100, 96_000), (22_050, 44_100)] {
            let input = sine_at(from, 997.0, 0.5, from as usize);
            let output = convert(&input, from, to, 700);
            let expected = sine_at(to, 997.0, 0.5, to as usize);
            assert_eq!(output.len(), expected.len(), "{from} to {to}");
            // The filter sees silence before the first frame and after the last one.
            let edge = 200 * CHANNELS;
            let middle = edge..output.len() - edge;
            let error = max_difference(&output[middle.clone()], &expected[middle]);
            assert!(error < 1e-3, "{from} to {to}: {error}");
        }
    }

    #[test]
    fn how_the_input_is_cut_does_not_matter() {
        let input = sine_at(44_100, 440.0, 0.5, 10_000);
        let whole = convert(&input, 44_100, 48_000, input.len());
        for piece in [1, 512, 1_029, 4_000] {
            assert_eq!(convert(&input, 44_100, 48_000, piece), whole, "pieces of {piece}");
        }
    }

    #[test]
    fn even_a_very_short_sound_keeps_its_length() {
        for frames in [0, 1, 100, 1_029] {
            let output = convert(&vec![0.1; frames * CHANNELS], 44_100, 48_000, 64);
            let expected = convert_frames(frames as u64, 44_100, 48_000);
            assert_eq!(output.len() as u64 / 2, expected, "{frames} frames");
        }
    }

    #[test]
    fn after_a_reset_nothing_is_left_of_the_previous_audio() {
        let mut resampler = Resampler::new(44_100, 48_000).unwrap();
        resampler.process(&sine_at(44_100, 440.0, 1.0, 5_000), &mut Vec::new());
        resampler.reset();
        let mut out = Vec::new();
        resampler.process(&vec![0.0; 4_000], &mut out);
        resampler.finish(&mut out);
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn an_impossible_rate_is_an_error() {
        assert!(Resampler::new(0, 48_000).is_err());
    }
}
