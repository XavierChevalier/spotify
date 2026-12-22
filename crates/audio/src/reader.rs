//! A track as a sequence of blocks at the mixing rate.

use std::time::Duration;

use sillon_application::ports::{PortError, PortResult, TrackStream};

use crate::{
    decoder::Decoder,
    pcm::{CHANNELS, MIX_RATE, convert_frames, frames_in},
    resample::Resampler,
};

/// Decodes a track ahead of its playback. Every method may block on the network.
#[derive(Debug)]
pub struct TrackReader {
    decoder: Decoder,
    /// `None` when the track already is at [`MIX_RATE`].
    resampler: Option<Resampler>,
    ended: bool,
    /// Failure met after some audio was read: reported once that audio was handed over.
    failure: Option<PortError>,
}

/// Consecutive frames of a track.
#[derive(Debug, Default)]
pub struct Block {
    pub samples: Vec<f32>,
    /// The track has nothing after this block.
    pub last: bool,
}

impl TrackReader {
    pub fn open(stream: TrackStream) -> PortResult<Self> {
        let decoder = Decoder::open(stream.source, stream.format)?;
        let resampler = match decoder.sample_rate() {
            MIX_RATE => None,
            rate => Some(Resampler::new(rate, MIX_RATE)?),
        };
        Ok(Self { decoder, resampler, ended: false, failure: None })
    }

    /// Length at [`MIX_RATE`].
    pub fn total_frames(&self) -> Option<u64> {
        let total = self.decoder.total_frames()?;
        Some(convert_frames(total, self.decoder.sample_rate(), MIX_RATE))
    }

    /// Continues from `position`, or from the end when the track is shorter.
    pub fn seek(&mut self, position: Duration) -> PortResult<()> {
        self.decoder.seek(frames_in(position, self.decoder.sample_rate()))?;
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        self.ended = false;
        self.failure = None;
        Ok(())
    }

    /// Reads at least `frames` frames, less only when the track ends or fails first.
    pub fn read(&mut self, frames: usize) -> PortResult<Block> {
        if let Some(failure) = self.failure.take() {
            return Err(failure);
        }
        let mut samples = Vec::with_capacity((frames + 8_192) * CHANNELS);
        let mut decoded = Vec::new();
        while !self.ended && samples.len() < frames * CHANNELS {
            match self.read_packet(&mut decoded, &mut samples) {
                Ok(more) => self.ended = !more,
                Err(failure) if samples.is_empty() => return Err(failure),
                Err(failure) => {
                    self.failure = Some(failure);
                    break;
                }
            }
        }
        Ok(Block { samples, last: self.ended })
    }

    fn read_packet(&mut self, decoded: &mut Vec<f32>, out: &mut Vec<f32>) -> PortResult<bool> {
        let Some(resampler) = &mut self.resampler else { return self.decoder.decode(out) };
        decoded.clear();
        let more = self.decoder.decode(decoded)?;
        resampler.process(decoded, out);
        if !more {
            resampler.finish(out);
        }
        Ok(more)
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use sillon_application::ports::StreamFormat;

    use super::*;
    use crate::test_support::{FlakySource, max_difference, sine, sine_at, wav, wav_stream};

    fn read_all(reader: &mut TrackReader, block_frames: usize) -> Vec<f32> {
        let mut samples = Vec::new();
        loop {
            let block = reader.read(block_frames).unwrap();
            samples.extend(block.samples);
            if block.last {
                return samples;
            }
        }
    }

    #[test]
    fn a_track_at_the_mixing_rate_is_handed_over_unchanged() {
        let tone = sine(440.0, 0.5, 100_000);
        let mut reader = TrackReader::open(wav_stream(&tone, 2, MIX_RATE)).unwrap();
        assert_eq!(reader.total_frames(), Some(100_000));
        assert_eq!(read_all(&mut reader, 10_000), tone);
    }

    #[test]
    fn a_track_at_another_rate_is_converted() {
        let tone = sine_at(48_000, 440.0, 0.5, 48_000);
        let mut reader = TrackReader::open(wav_stream(&tone, 2, 48_000)).unwrap();
        assert_eq!(reader.total_frames(), Some(44_100));
        let converted = read_all(&mut reader, 10_000);
        assert_eq!(converted.len(), 2 * 44_100);
        let expected = sine(440.0, 0.5, 44_100);
        assert!(max_difference(&converted[400..80_000], &expected[400..80_000]) < 1e-3);
    }

    #[test]
    fn a_seek_restarts_from_the_requested_time() {
        for rate in [44_100, 48_000] {
            let tone = sine_at(rate, 440.0, 0.5, rate as usize);
            let mut reader = TrackReader::open(wav_stream(&tone, 2, rate)).unwrap();
            reader.read(10_000).unwrap();
            reader.seek(Duration::from_millis(500)).unwrap();
            let rest = read_all(&mut reader, 10_000);
            assert_eq!(rest.len(), 2 * 22_050, "{rate}");
            let expected = &sine(440.0, 0.5, 44_100)[2 * 22_050..];
            assert!(max_difference(&rest[400..40_000], &expected[400..40_000]) < 1e-3, "{rate}");
        }
    }

    #[test]
    fn a_failure_is_reported_after_the_audio_that_came_before_it() {
        let bytes = wav(&sine(440.0, 0.5, 200_000), 2, MIX_RATE);
        let source = FlakySource::new(bytes, 800_000, || io::ErrorKind::TimedOut.into());
        let stream = TrackStream {
            source: Box::new(source),
            format: StreamFormat::Wav,
            normalization_gain_db: None,
        };
        let mut reader = TrackReader::open(stream).unwrap();
        let block = reader.read(200_000).unwrap();
        assert!(block.samples.len() > 100_000 && !block.last);
        assert_eq!(reader.read(200_000).unwrap_err(), PortError::Offline);
    }

    #[test]
    fn a_seek_past_the_end_leaves_nothing() {
        let tone = sine(440.0, 0.5, 1_000);
        let mut reader = TrackReader::open(wav_stream(&tone, 2, MIX_RATE)).unwrap();
        reader.seek(Duration::from_hours(1)).unwrap();
        let block = reader.read(1_000).unwrap();
        assert!(block.samples.is_empty() && block.last);
    }
}
