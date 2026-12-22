//! From encoded bytes to interleaved stereo samples at the track's own rate.

use std::{
    fmt,
    io::{self, Read, Seek, SeekFrom},
};

use sillon_application::ports::{PortError, PortResult, StreamFormat, StreamSource};
use symphonia::core::{
    audio::{Channels, GenericAudioBufferRef, Position},
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    errors::{Error, SeekErrorKind},
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions},
    meta::MetadataOptions,
    packet::Packet,
    units::{TimeBase, Timestamp},
};

use crate::pcm::CHANNELS;

/// Largest block of a FLAC file, in frames.
const MAX_FLAC_BLOCK: u64 = 65_536;
/// An MP3 frame is only right once the two before it were decoded: the codec overlaps them.
const MP3_WARM_UP: u64 = 2 * 1_152;

/// Codecs that need help to seek.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    Flac,
    Mp3,
    Other,
}

/// Decodes one track, packet by packet. Encoder delay and padding are trimmed when the format
/// tells them, so that the output has exactly the frames of the original recording.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    codec: Box<dyn AudioDecoder>,
    track_id: u32,
    rate: u32,
    time_base: TimeBase,
    total_frames: Option<u64>,
    /// Timestamp of frame 0, in frames. Zero but for streams cut out of a longer one.
    origin: i64,
    codec_kind: Codec,
    /// Set by a seek to the end, which some formats refuse.
    at_end: bool,
    /// Frames before this one are decoded but not delivered. Set by a seek.
    deliver_from: u64,
    /// First packet, decoded on opening to check that there is something to play.
    first: Option<Vec<f32>>,
    fold: Vec<[f32; CHANNELS]>,
    scratch: Vec<f32>,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("codec", &self.codec.codec_info().short_name)
            .field("rate", &self.rate)
            .field("total_frames", &self.total_frames)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// Reads the headers and the first packet. May block as long as `source` does.
    pub fn open(source: Box<dyn StreamSource>, format: StreamFormat) -> PortResult<Self> {
        let mut hint = Hint::new();
        hint.with_extension(match format {
            StreamFormat::OggVorbis => "ogg",
            StreamFormat::Mp3 => "mp3",
            StreamFormat::Flac => "flac",
            StreamFormat::Wav => "wav",
        });
        let stream = MediaSourceStream::new(
            Box::new(SeekableSource(source)),
            MediaSourceStreamOptions::default(),
        );
        let format = symphonia::default::get_probe()
            .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
            .map_err(to_port_error)?;

        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| PortError::Protocol("no audio track".into()))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or_else(|| PortError::Protocol("unknown audio codec".into()))?;
        let codec = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(to_port_error)?;
        let codec_kind = match codec.codec_info().short_name {
            "flac" => Codec::Flac,
            "mp3" => Codec::Mp3,
            _ => Codec::Other,
        };
        let time_base = track
            .time_base
            .ok_or_else(|| PortError::Protocol("track without a time base".into()))?;

        let mut decoder = Self {
            track_id: track.id,
            rate: 0,
            time_base,
            total_frames: track.num_frames,
            origin: 0,
            codec_kind,
            at_end: false,
            deliver_from: 0,
            first: None,
            fold: Vec::new(),
            scratch: Vec::new(),
            codec,
            format,
        };
        decoder.read_first_packet()?;
        Ok(decoder)
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// Length of the track. Exact for the formats that carry it, else an estimate.
    pub fn total_frames(&self) -> Option<u64> {
        self.total_frames
    }

    /// Appends the frames of the next packet to `out`. Returns `false` at the end of the track.
    pub fn decode(&mut self, out: &mut Vec<f32>) -> PortResult<bool> {
        if let Some(first) = self.first.take() {
            out.extend(first);
            return Ok(true);
        }
        if self.at_end {
            return Ok(false);
        }
        let Some(start) = self.decode_packet()? else { return Ok(false) };
        let frames = self.scratch.len() / CHANNELS;
        let skipped = self.deliver_from.saturating_sub(start).min(frames as u64) as usize;
        out.extend_from_slice(&self.scratch[skipped * CHANNELS..]);
        Ok(true)
    }

    /// Makes `frame` the next one to be delivered, or the end when the track is shorter.
    pub fn seek(&mut self, frame: u64) -> PortResult<()> {
        let frame = self.total_frames.map_or(frame, |total| frame.min(total));
        self.first = None;
        self.deliver_from = frame;
        self.at_end = self.total_frames == Some(frame);
        if self.at_end {
            return Ok(());
        }
        let landing = match self.codec_kind {
            Codec::Mp3 => frame.saturating_sub(MP3_WARM_UP),
            Codec::Flac if frame < MAX_FLAC_BLOCK => {
                // symphonia 0.6.1 remembers the last header it read when it goes back to the very
                // first block, and then rejects all those that follow. Passing through a later
                // block makes it forget. A failure only means that the file is a single block.
                let _ = self.seek_format(MAX_FLAC_BLOCK.min(self.total_frames.unwrap_or(1) - 1));
                frame
            }
            Codec::Flac | Codec::Other => frame,
        };
        match self.seek_format(landing) {
            Ok(()) => {}
            Err(Error::SeekError(SeekErrorKind::OutOfRange)) => self.at_end = true,
            Err(error) => return Err(to_port_error(error)),
        }
        self.codec.reset();
        Ok(())
    }

    fn seek_format(&mut self, frame: u64) -> Result<(), Error> {
        let frame = i64::try_from(frame).unwrap_or(i64::MAX);
        let ts = self.timestamp_of(self.origin.saturating_add(frame));
        let to = SeekTo::Timestamp { ts, track_id: self.track_id };
        self.format.seek(SeekMode::Accurate, to).map(|_| ())
    }

    fn read_first_packet(&mut self) -> PortResult<()> {
        let start = loop {
            let start = self.decode_packet()?;
            if start.is_none() || !self.scratch.is_empty() {
                break start;
            }
        };
        let Some(start) = start else {
            return Err(PortError::Protocol("a track without a single sample".into()));
        };
        self.origin = i64::try_from(start).unwrap_or(0);
        self.total_frames = self.total_frames.map(|total| total.saturating_sub(start));
        self.first = Some(self.scratch.clone());
        Ok(())
    }

    /// Decodes one packet into `scratch` (which may stay empty) and returns the position of its
    /// first frame, or `None` at the end of the track.
    fn decode_packet(&mut self) -> PortResult<Option<u64>> {
        self.scratch.clear();
        let Some(packet) = self.next_packet()? else { return Ok(None) };
        let audio = match self.codec.decode(&packet) {
            Ok(audio) => audio,
            // One damaged packet is a short gap, not a reason to stop the track.
            Err(Error::DecodeError(reason)) => {
                log::debug!("skipped a damaged audio packet: {reason}");
                return Ok(Some(0));
            }
            Err(error) => return Err(to_port_error(error)),
        };
        if self.rate != audio.spec().rate() || self.fold.len() != audio.spec().channels().count() {
            self.rate = audio.spec().rate();
            self.fold = fold_down(audio.spec().channels());
        }
        fold_into(&audio, &self.fold, &mut self.scratch);
        let first = packet.pts.saturating_add(packet.trim_start);
        Ok(Some(u64::try_from(self.frame_at(first) - self.origin).unwrap_or(0)))
    }

    fn next_packet(&mut self) -> PortResult<Option<Packet>> {
        loop {
            match self.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track_id => return Ok(Some(packet)),
                Ok(Some(_)) => {}
                // A reset announces another recording appended to this one: not our track.
                Ok(None) | Err(Error::ResetRequired) => return Ok(None),
                // Files cut short are played up to the cut.
                Err(Error::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(error) => return Err(to_port_error(error)),
            }
        }
    }

    fn frame_at(&self, timestamp: Timestamp) -> i64 {
        let ticks = i128::from(timestamp.get()) * i128::from(self.time_base.numer.get());
        let frames = ticks * i128::from(self.rate) / i128::from(self.time_base.denom.get());
        i64::try_from(frames).unwrap_or(i64::MAX)
    }

    fn timestamp_of(&self, frame: i64) -> Timestamp {
        let ticks = i128::from(frame) * i128::from(self.time_base.denom.get());
        let per_tick = i128::from(self.time_base.numer.get()) * i128::from(self.rate.max(1));
        Timestamp::new(i64::try_from(ticks / per_tick).unwrap_or(i64::MAX))
    }
}

/// How much of each channel goes to the left and to the right.
fn fold_down(channels: &Channels) -> Vec<[f32; CHANNELS]> {
    const LEFT: Position = Position::FRONT_LEFT
        .union(Position::REAR_LEFT)
        .union(Position::SIDE_LEFT)
        .union(Position::FRONT_LEFT_CENTER);
    const RIGHT: Position = Position::FRONT_RIGHT
        .union(Position::REAR_RIGHT)
        .union(Position::SIDE_RIGHT)
        .union(Position::FRONT_RIGHT_CENTER);
    const BASS: Position = Position::LFE1.union(Position::LFE2);
    const CENTER_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;

    let mut weights: Vec<[f32; CHANNELS]> = match channels {
        Channels::Positioned(positions) if channels.count() > 1 => positions
            .iter()
            .map(|position| {
                if LEFT.contains(position) {
                    [1.0, 0.0]
                } else if RIGHT.contains(position) {
                    [0.0, 1.0]
                } else if BASS.contains(position) {
                    [0.0; CHANNELS] // Meant for a subwoofer; the main channels carry it too.
                } else {
                    [CENTER_GAIN; CHANNELS]
                }
            })
            .collect(),
        Channels::Discrete(2) => vec![[1.0, 0.0], [0.0, 1.0]],
        _ => vec![[1.0; CHANNELS]; channels.count()],
    };
    // Scaled so that every channel at full level still fits.
    for side in 0..CHANNELS {
        let sum: f32 = weights.iter().map(|weight| weight[side]).sum();
        for weight in &mut weights {
            weight[side] /= sum.max(1.0);
        }
    }
    weights
}

fn fold_into(audio: &GenericAudioBufferRef<'_>, fold: &[[f32; CHANNELS]], out: &mut Vec<f32>) {
    audio.copy_to_vec_interleaved(out);
    match fold {
        [[1.0, 0.0], [0.0, 1.0]] => {}
        [_] => {
            *out = out.iter().flat_map(|&sample| [sample; CHANNELS]).collect();
        }
        _ => {
            *out = out
                .chunks_exact(fold.len())
                .flat_map(|frame| {
                    let mut folded = [0.0; CHANNELS];
                    for (sample, weight) in frame.iter().zip(fold) {
                        folded[0] += sample * weight[0];
                        folded[1] += sample * weight[1];
                    }
                    folded
                })
                .collect();
        }
    }
    // A single NaN would stay in the memory of the equalizer filters for the rest of the track.
    for sample in out {
        if !sample.is_finite() {
            *sample = 0.0;
        }
    }
}

/// Lets symphonia read a [`StreamSource`].
struct SeekableSource(Box<dyn StreamSource>);

impl Read for SeekableSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for SeekableSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl MediaSource for SeekableSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.0.len()
    }
}

/// Sources report failures as `io::Error`. When one wraps a [`PortError`], that is the cause.
fn to_port_error(error: Error) -> PortError {
    let Error::IoError(error) = error else {
        return PortError::Protocol(format!("unreadable audio: {error}"));
    };
    if let Some(cause) = error.get_ref().and_then(|inner| inner.downcast_ref::<PortError>()) {
        return cause.clone();
    }
    match error.kind() {
        io::ErrorKind::NotConnected
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::NetworkDown
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::TimedOut => PortError::Offline,
        _ => PortError::Protocol(format!("unreadable audio: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        FlakySource, MemorySource, max_difference, sine, sine_at, wav, wav_stream,
    };

    const CHIRP_FRAMES: usize = 88_200;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn open(bytes: Vec<u8>, format: StreamFormat) -> Decoder {
        Decoder::open(Box::new(MemorySource::new(bytes)), format).unwrap()
    }

    fn chirps() -> [(&'static str, Decoder); 2] {
        [
            ("ogg", open(fixture("chirp.ogg"), StreamFormat::OggVorbis)),
            ("mp3", open(fixture("chirp.mp3"), StreamFormat::Mp3)),
        ]
    }

    fn drain(decoder: &mut Decoder) -> Vec<f32> {
        let mut samples = Vec::new();
        while decoder.decode(&mut samples).unwrap() {}
        samples
    }

    fn decode_wav(samples: &[f32], channels: u16) -> Vec<f32> {
        let stream = wav_stream(samples, channels, 44_100);
        drain(&mut Decoder::open(stream.source, stream.format).unwrap())
    }

    /// What `fixtures/generate.sh` encoded in the left and right channels.
    fn chirp() -> Vec<f32> {
        (0..CHIRP_FRAMES)
            .flat_map(|frame| {
                let t = frame as f64 / 44_100.0;
                let tau = std::f64::consts::TAU;
                [(200.0 + 250.0 * t) * t, 440.0 * t]
                    .map(|cycles| (0.5 * (tau * cycles).sin()) as f32)
            })
            .collect()
    }

    #[test]
    fn uncompressed_audio_is_decoded_bit_for_bit() {
        let tone = sine(440.0, 0.5, 10_000);
        assert_eq!(decode_wav(&tone, 2), tone);
    }

    #[test]
    fn compressed_audio_starts_and_ends_exactly_like_the_original() {
        for (name, mut decoder) in chirps() {
            assert_eq!(decoder.sample_rate(), 44_100, "{name}");
            assert_eq!(decoder.total_frames(), Some(CHIRP_FRAMES as u64), "{name}");
            let error = max_difference(&drain(&mut decoder), &chirp());
            // Half of what a shift of a single frame would give.
            assert!(error < 0.06, "{name}: {error}");
        }
    }

    #[test]
    fn mono_is_played_on_both_sides() {
        let mut decoder = open(fixture("tone_mono_48k.flac"), StreamFormat::Flac);
        assert_eq!(decoder.sample_rate(), 48_000);
        let samples = drain(&mut decoder);
        assert_eq!(samples.len(), 2 * 48_000);
        assert!(samples.chunks(2).all(|frame| frame[0] == frame[1]));
        let expected = sine_at(48_000, 440.0, 0.5, 48_000);
        assert!(max_difference(&samples, &expected) < 1e-3);
    }

    #[test]
    fn surround_is_folded_down_without_clipping() {
        // Front left, front right, center, bass, surround left, surround right.
        let left_only = decode_wav(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], 6);
        assert!(left_only[0] > 0.3 && left_only[1] == 0.0);
        let center = decode_wav(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], 6);
        assert!(center[0] > 0.2 && center[0] == center[1]);
        let right_surround = decode_wav(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0], 6);
        assert!(right_surround[0] == 0.0 && right_surround[1] > 0.2);
        let all = decode_wav(&[1.0; 6], 6);
        assert!(all.iter().all(|sample| *sample <= 1.0));
    }

    #[test]
    fn seeking_lands_on_the_exact_frame() {
        let mut flac = open(fixture("tone_mono_48k.flac"), StreamFormat::Flac);
        let mut wav = {
            let stream = wav_stream(&sine(440.0, 0.5, CHIRP_FRAMES), 2, 44_100);
            Decoder::open(stream.source, stream.format).unwrap()
        };
        let [(_, mut ogg), (_, mut mp3)] = chirps();
        for (name, decoder) in
            [("flac", &mut flac), ("wav", &mut wav), ("ogg", &mut ogg), ("mp3", &mut mp3)]
        {
            let whole = drain(decoder);
            for frame in [44_101, 0, 30_000, 1, 47_999] {
                decoder.seek(frame).unwrap();
                let rest = drain(decoder);
                let error = max_difference(&rest, &whole[frame as usize * 2..]);
                assert!(error < 1e-3, "{name} from {frame}: {error}");
            }
        }
    }

    #[test]
    fn seeking_past_the_end_leaves_nothing_to_play() {
        for (name, mut decoder) in chirps() {
            decoder.seek(u64::MAX).unwrap();
            assert!(drain(&mut decoder).is_empty(), "{name}");
        }
    }

    #[test]
    fn a_file_cut_short_plays_up_to_the_cut() {
        for (name, format) in
            [("chirp.ogg", StreamFormat::OggVorbis), ("chirp.mp3", StreamFormat::Mp3)]
        {
            let mut bytes = fixture(name);
            bytes.truncate(bytes.len() * 3 / 4);
            assert!(drain(&mut open(bytes, format)).len() > CHIRP_FRAMES, "{name}");
        }
    }

    #[test]
    fn corrupt_samples_never_reach_the_filters() {
        let decoded = decode_wav(&[f32::NAN, f32::INFINITY, 0.5, -0.5], 2);
        assert_eq!(decoded, [0.0, 0.0, 0.5, -0.5]);
    }

    #[test]
    fn something_that_is_not_audio_is_refused() {
        for bytes in [Vec::new(), vec![0; 4_096], b"<html>not music</html>".to_vec()] {
            let source = Box::new(MemorySource::new(bytes));
            let error = Decoder::open(source, StreamFormat::OggVorbis).unwrap_err();
            assert!(matches!(error, PortError::Protocol(_)), "{error:?}");
        }
    }

    #[test]
    fn a_read_failure_keeps_its_cause() {
        let cases: [(fn() -> io::Error, PortError); 3] = [
            (|| io::Error::other(PortError::Unauthorized), PortError::Unauthorized),
            (|| io::ErrorKind::ConnectionReset.into(), PortError::Offline),
            (|| io::ErrorKind::TimedOut.into(), PortError::Offline),
        ];
        for (error, expected) in cases {
            let bytes = wav(&sine(440.0, 0.5, 200_000), 2, 44_100);
            let source = FlakySource::new(bytes, 200_000, error);
            let mut decoder = Decoder::open(Box::new(source), StreamFormat::Wav).unwrap();
            let mut samples = Vec::new();
            let failure = loop {
                match decoder.decode(&mut samples) {
                    Ok(more) => assert!(more, "the failure was taken for the end"),
                    Err(error) => break error,
                }
            };
            assert_eq!(failure, expected);
            assert!(!samples.is_empty());
        }
    }
}
