//! Cost of one second of music. The real-time factor is one second over the measured time.

// A benchmark that cannot run has nothing to report.
#![allow(clippy::unwrap_used)]

use std::{
    f32::consts::TAU,
    hint::black_box,
    io::{self, Cursor, Read, Seek, SeekFrom},
    time::Duration,
};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use sillon_application::ports::{AudioSettings, StreamFormat, StreamSource};
use sillon_audio::{
    decoder::Decoder,
    master::Master,
    mixer::{Mixer, Source},
    pcm::{CHANNELS, MIX_RATE},
};
use sillon_domain::EqualizerCurve;

const OUTPUT_RATE: u32 = 48_000;
const SECOND: usize = MIX_RATE as usize;
/// As the engine does.
const BLOCK_FRAMES: usize = 1_024;
const CROSSFADE: Duration = Duration::from_secs(12);

struct Fixture(Cursor<&'static [u8]>);

impl Read for Fixture {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for Fixture {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl StreamSource for Fixture {
    fn len(&self) -> Option<u64> {
        Some(self.0.get_ref().len() as u64)
    }
}

/// One second of a tone, repeated.
struct Tone {
    second: Vec<f32>,
    position: usize,
    frames: usize,
}

impl Tone {
    fn new(frequency: f32, frames: usize) -> Self {
        let angle = |frame: usize| TAU * frequency * frame as f32 / SECOND as f32;
        let second = (0..SECOND).flat_map(|frame| [0.5 * angle(frame).sin(); CHANNELS]).collect();
        Self { second, position: 0, frames }
    }
}

impl Source for Tone {
    fn available(&self) -> usize {
        self.frames - self.position
    }

    fn read(&mut self, out: &mut [f32]) {
        for frame in out.chunks_exact_mut(CHANNELS) {
            let at = self.position % SECOND * CHANNELS;
            frame.copy_from_slice(&self.second[at..at + CHANNELS]);
            self.position += 1;
        }
    }

    fn is_over(&self) -> bool {
        self.available() == 0
    }

    fn remaining(&self) -> Option<u64> {
        Some(self.available() as u64)
    }

    fn length(&self) -> Option<u64> {
        Some(self.frames as u64)
    }

    fn normalization_db(&self) -> Option<f32> {
        Some(-3.0)
    }
}

fn decode(c: &mut Criterion) {
    c.bench_function("decode one second of Vorbis", |b| {
        b.iter(|| {
            let file = Fixture(Cursor::new(include_bytes!("../tests/fixtures/chirp.ogg")));
            let mut decoder = Decoder::open(Box::new(file), StreamFormat::OggVorbis).unwrap();
            let mut samples = Vec::with_capacity(2 * SECOND * CHANNELS);
            while samples.len() < SECOND * CHANNELS {
                assert!(decoder.decode(&mut samples).unwrap());
            }
            samples
        });
    });
}

/// A mixer one second into a crossfade, with every band of the equalizer in use.
fn crossfading_mixer() -> Mixer<Tone> {
    let mut mixer = Mixer::new(&AudioSettings {
        crossfade: CROSSFADE,
        equalizer: EqualizerCurve::new([6.0, 4.0, -3.0, 2.0, -2.0, 4.0, 6.0]),
        ..AudioSettings::default()
    });
    // Tracks long enough for the crossfade not to be shortened, the first one near its end.
    let mut leaving = Tone::new(440.0, 60 * SECOND);
    leaving.position = 48 * SECOND;
    mixer.play(leaving);
    mixer.set_next(Some(Tone::new(660.0, 60 * SECOND)));
    let mut warm_up = vec![0.0; SECOND * CHANNELS];
    let rendered = mixer.render(&mut warm_up);
    assert_eq!(rendered.joined_at, Some(0), "the crossfade is on");
    mixer
}

fn mix(c: &mut Criterion) {
    c.bench_function("mix one second at 48 kHz, equalizer and crossfade", |b| {
        let mut master = Master::new(OUTPUT_RATE).unwrap();
        let mut block = [0.0; BLOCK_FRAMES * CHANNELS];
        let mut out = Vec::with_capacity(2 * OUTPUT_RATE as usize * CHANNELS);
        b.iter_batched_ref(
            crossfading_mixer,
            |mixer| {
                out.clear();
                for _ in 0..SECOND.div_ceil(BLOCK_FRAMES) {
                    mixer.render(&mut block);
                    master.process(&block, &mut out);
                }
                black_box(out.len())
            },
            BatchSize::LargeInput,
        );
    });
}

criterion_group!(benches, decode, mix);
criterion_main!(benches);
