//! Synthesized signals and in-memory streams for the unit tests.

use std::{
    collections::HashMap,
    f32::consts::TAU,
    io::{self, Cursor, Read, Seek, SeekFrom},
    sync::Arc,
};

use parking_lot::Mutex;
use sillon_application::ports::{
    AudioQuality, PortError, PortResult, StreamFormat, StreamSource, TrackStream, TrackStreams,
};
use sillon_domain::TrackId;

use crate::pcm::{CHANNELS, MIX_RATE};

/// Bytes already in memory.
pub struct MemorySource(Cursor<Vec<u8>>);

impl MemorySource {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Cursor::new(bytes))
    }
}

impl Read for MemorySource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for MemorySource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl StreamSource for MemorySource {
    fn len(&self) -> Option<u64> {
        Some(self.0.get_ref().len() as u64)
    }
}

/// 32-bit float WAV file, so that decoding it gives back exactly `samples`.
pub fn wav(samples: &[f32], channels: u16, rate: u32) -> Vec<u8> {
    let data_len = u32::try_from(samples.len() * 4).unwrap();
    let block = channels * 4;
    let mut file = Vec::with_capacity(44 + data_len as usize);
    file.extend(b"RIFF");
    file.extend((36 + data_len).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(3_u16.to_le_bytes()); // IEEE float
    file.extend(channels.to_le_bytes());
    file.extend(rate.to_le_bytes());
    file.extend((rate * u32::from(block)).to_le_bytes());
    file.extend(block.to_le_bytes());
    file.extend(32_u16.to_le_bytes());
    file.extend(b"data");
    file.extend(data_len.to_le_bytes());
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    file
}

pub fn wav_stream(samples: &[f32], channels: u16, rate: u32) -> TrackStream {
    TrackStream {
        source: Box::new(MemorySource::new(wav(samples, channels, rate))),
        format: StreamFormat::Wav,
        normalization_gain_db: None,
    }
}

/// Stereo sine at [`MIX_RATE`], the same on both sides.
pub fn sine(frequency: f32, amplitude: f32, frames: usize) -> Vec<f32> {
    sine_at(MIX_RATE, frequency, amplitude, frames)
}

pub fn sine_at(rate: u32, frequency: f32, amplitude: f32, frames: usize) -> Vec<f32> {
    let step = f64::from(frequency) / f64::from(rate);
    (0..frames)
        .flat_map(|frame| {
            let cycle = (frame as f64 * step).fract() as f32;
            [amplitude * (TAU * cycle).sin(); CHANNELS]
        })
        .collect()
}

pub fn rms(samples: &[f32]) -> f32 {
    let sum: f64 = samples.iter().map(|&sample| f64::from(sample).powi(2)).sum();
    (sum / samples.len().max(1) as f64).sqrt() as f32
}

pub fn left(samples: &[f32]) -> Vec<f32> {
    samples.iter().step_by(CHANNELS).copied().collect()
}

pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// Largest difference between two signals of the same length.
pub fn max_difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "signals of different lengths");
    a.iter().zip(b).fold(0.0, |max, (a, b)| max.max((a - b).abs()))
}

/// Tracks made of samples, by identifier. Remembers which ones were opened.
#[derive(Default)]
pub struct FakeStreams {
    tracks: Mutex<HashMap<TrackId, Recipe>>,
    opened: Mutex<Vec<TrackId>>,
}

type Recipe = Arc<dyn Fn() -> PortResult<TrackStream> + Send + Sync>;

impl FakeStreams {
    pub fn add(
        &self,
        id: &str,
        recipe: impl Fn() -> PortResult<TrackStream> + Send + Sync + 'static,
    ) {
        self.tracks.lock().insert(id.into(), Arc::new(recipe));
    }

    /// Stereo samples at [`MIX_RATE`].
    pub fn add_samples(&self, id: &str, samples: impl Into<Vec<f32>>) {
        let samples = samples.into();
        self.add(id, move || Ok(wav_stream(&samples, 2, MIX_RATE)));
    }

    pub fn opened(&self) -> Vec<String> {
        self.opened.lock().iter().map(ToString::to_string).collect()
    }
}

impl TrackStreams for FakeStreams {
    fn open(&self, id: &TrackId, _: AudioQuality) -> PortResult<TrackStream> {
        self.opened.lock().push(id.clone());
        // Not under the lock: a recipe may block, and other tracks must still open.
        let recipe = self.tracks.lock().get(id).cloned();
        recipe.map_or(Err(PortError::NotFound), |recipe| recipe())
    }
}

/// Serves the first bytes, then fails once like a lost connection. It works again afterwards, so
/// that a failure nobody remembers goes unnoticed, and the test fails.
pub struct FlakySource {
    inner: MemorySource,
    healthy_bytes: Option<usize>,
    error: fn() -> io::Error,
}

impl FlakySource {
    pub fn new(bytes: Vec<u8>, healthy_bytes: usize, error: fn() -> io::Error) -> Self {
        Self { inner: MemorySource::new(bytes), healthy_bytes: Some(healthy_bytes), error }
    }
}

impl Read for FlakySource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(left) = &mut self.healthy_bytes else { return self.inner.read(buffer) };
        if *left == 0 {
            self.healthy_bytes = None;
            return Err((self.error)());
        }
        let len = buffer.len().min(*left);
        let read = self.inner.read(&mut buffer[..len])?;
        *left -= read;
        Ok(read)
    }
}

impl Seek for FlakySource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

impl StreamSource for FlakySource {
    fn len(&self) -> Option<u64> {
        self.inner.len()
    }
}
