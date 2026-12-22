//! The bytes handed to the decoder: decrypted on the fly, without the service's own header.

use std::io::{self, Read, Seek, SeekFrom};

use librespot_audio::AudioDecrypt;
use sillon_application::ports::StreamSource;

use crate::service::{EncryptedAudio, ReadSeek};

/// The service puts a page of its own before the standard Ogg stream.
const OGG_START: u64 = 0xa7;
/// Where that page holds the gain of the track, a little-endian `f32` in dB.
const GAIN_AT: usize = 144;
const OGG_MAGIC: &[u8; 4] = b"OggS";
const PREAMBLE_LEN: usize = OGG_START as usize + OGG_MAGIC.len();

/// Beyond this, a stored gain is a parsing accident rather than a loudness correction.
const MAX_GAIN_DB: f32 = 40.0;

/// Bytes read in a row that tell playback from the jumps a decoder makes to open a file.
const READ_AHEAD_AFTER: u64 = 16 * 1024;

/// Clear bytes of one track, starting at the first byte a decoder understands.
pub(crate) struct TrackSource {
    audio: AudioDecrypt<Box<dyn ReadSeek>>,
    start: u64,
    len: u64,
    /// Relative to `start`. May be past the end, as for a file.
    position: u64,
    /// Bytes read since the last jump.
    in_a_row: u64,
    reading_ahead: bool,
    read_ahead: Box<dyn Fn(bool) + Send + Sync>,
}

/// The decrypted bytes are not what they should be.
#[derive(Debug)]
pub(crate) enum OpenError {
    Damaged,
    Io(io::Error),
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Damaged,
            _ => Self::Io(error),
        }
    }
}

impl TrackSource {
    /// Opens an Ogg Vorbis file. Also returns the gain stored in its header, in dB.
    pub fn ogg(audio: EncryptedAudio) -> Result<(Self, Option<f32>), OpenError> {
        let mut source = Self::plain(audio);
        let mut preamble = [0; PREAMBLE_LEN];
        source.audio.read_exact(&mut preamble)?;
        if !preamble.ends_with(OGG_MAGIC) {
            return Err(OpenError::Damaged);
        }
        source.audio.seek(SeekFrom::Start(OGG_START))?;
        source.start = OGG_START;
        source.len -= OGG_START;
        Ok((source, stored_gain(&preamble)))
    }

    /// Opens a file without header.
    pub fn plain(audio: EncryptedAudio) -> Self {
        Self {
            audio: AudioDecrypt::new(Some(audio.key), audio.data),
            start: 0,
            len: audio.len,
            position: 0,
            in_a_row: 0,
            reading_ahead: false,
            read_ahead: audio.read_ahead,
        }
    }

    fn set_reading_ahead(&mut self, on: bool) {
        if self.reading_ahead != on {
            self.reading_ahead = on;
            (self.read_ahead)(on);
        }
    }
}

fn stored_gain(preamble: &[u8; PREAMBLE_LEN]) -> Option<f32> {
    let bytes = preamble[GAIN_AT..].first_chunk()?;
    let gain = f32::from_le_bytes(*bytes);
    (gain.abs() <= MAX_GAIN_DB).then_some(gain)
}

impl Read for TrackSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.position);
        let wanted = usize::try_from(left).unwrap_or(usize::MAX).min(buffer.len());
        if wanted == 0 {
            return Ok(0);
        }
        let read = self.audio.read(&mut buffer[..wanted])?;
        self.position += read as u64;
        self.in_a_row += read as u64;
        if self.in_a_row >= READ_AHEAD_AFTER {
            self.set_reading_ahead(true);
        }
        Ok(read)
    }
}

impl Seek for TrackSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.len.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if target != self.position {
            // Downloading ahead of the old position would delay the bytes needed now.
            self.set_reading_ahead(false);
            self.in_a_row = 0;
            // librespot miscounts what is left to download when sent past the end.
            self.audio.seek(SeekFrom::Start(self.start + target.min(self.len)))?;
            self.position = target;
        }
        Ok(target)
    }
}

impl StreamSource for TrackSource {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use proptest::prelude::*;

    use super::*;
    use crate::testing::{encrypted, ogg_file};

    fn body(len: usize) -> Vec<u8> {
        let mut body = OGG_MAGIC.to_vec();
        body.extend((0..len).map(|i| (i * 7 % 251) as u8));
        body
    }

    #[test]
    fn the_decoder_only_sees_the_standard_stream_in_clear() {
        let body = body(1_000);
        let (mut source, _) = TrackSource::ogg(encrypted(&ogg_file(0.0, &body))).unwrap();
        let mut read = Vec::new();
        source.read_to_end(&mut read).unwrap();
        assert_eq!(read, body);
        assert_eq!(source.len(), Some(body.len() as u64));
    }

    #[test]
    fn a_file_without_header_is_served_whole() {
        let mut read = Vec::new();
        TrackSource::plain(encrypted(b"ID3 frames")).read_to_end(&mut read).unwrap();
        assert_eq!(read, b"ID3 frames");
    }

    #[test]
    fn the_gain_comes_from_the_header() {
        let gain = |stored| TrackSource::ogg(encrypted(&ogg_file(stored, &body(10)))).unwrap().1;
        assert_eq!(gain(-7.5), Some(-7.5));
        assert_eq!(gain(3.25), Some(3.25));
        assert_eq!(gain(f32::NAN), None);
        assert_eq!(gain(1.0e9), None);
    }

    #[test]
    fn what_does_not_decrypt_to_ogg_is_damaged() {
        let mut garbage = ogg_file(0.0, &body(100));
        garbage[OGG_START as usize] ^= 1;
        for file in [&garbage[..], &garbage[..50], &[]] {
            let result = TrackSource::ogg(encrypted(file)).map(|_| ());
            assert!(matches!(result, Err(OpenError::Damaged)), "{} bytes", file.len());
        }
    }

    #[test]
    fn seeking_before_the_start_is_refused_and_past_the_end_reads_nothing() {
        let (mut source, _) = TrackSource::ogg(encrypted(&ogg_file(0.0, &body(10)))).unwrap();
        let error = source.seek(SeekFrom::Current(-1)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(source.seek(SeekFrom::End(100)).unwrap(), 114);
        assert_eq!(source.read(&mut [0; 8]).unwrap(), 0);
        assert_eq!(source.seek(SeekFrom::Start(0)).unwrap(), 0);
        assert_eq!(source.read(&mut [0; 4]).unwrap(), 4);
    }

    /// Refuses what makes librespot miscount.
    struct Download(io::Cursor<Vec<u8>>);

    impl Read for Download {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Seek for Download {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            let position = self.0.seek(to)?;
            assert!(position <= self.0.get_ref().len() as u64, "sent to {position}");
            Ok(position)
        }
    }

    #[test]
    fn the_download_is_never_sent_past_its_end() {
        let mut audio = encrypted(&ogg_file(0.0, &body(10)));
        let mut data = Vec::new();
        audio.data.read_to_end(&mut data).unwrap();
        audio.data = Box::new(Download(io::Cursor::new(data)));
        let (mut source, _) = TrackSource::ogg(audio).unwrap();
        assert_eq!(source.seek(SeekFrom::End(100)).unwrap(), 114);
    }

    #[test]
    fn reading_ahead_starts_with_playback_and_pauses_at_each_jump() {
        let switches = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&switches);
        let mut audio = encrypted(&ogg_file(0.0, &body(100_000)));
        audio.read_ahead = Box::new(move |on| recorded.lock().push(on));
        let (mut source, _) = TrackSource::ogg(audio).unwrap();
        // How the switch moved while `len` bytes were read.
        let read = |source: &mut TrackSource, len: usize| {
            source.read_exact(&mut vec![0; len]).unwrap();
            std::mem::take(&mut *switches.lock())
        };
        let unchanged: Vec<bool> = vec![];

        assert_eq!(read(&mut source, 4_000), unchanged, "the decoder is still opening the file");
        source.seek(SeekFrom::End(-4_000)).unwrap();
        assert_eq!(read(&mut source, 4_000), unchanged);
        source.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(read(&mut source, 20_000), [true]);
        assert_eq!(read(&mut source, 20_000), unchanged, "already on");
        source.stream_position().unwrap();
        assert_eq!(read(&mut source, 10), unchanged, "asking for the position is not a jump");
        source.seek(SeekFrom::Start(90_000)).unwrap();
        assert_eq!(read(&mut source, 10), [false]);
    }

    #[derive(Clone, Debug)]
    enum Step {
        Read(usize),
        Seek(SeekFrom),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0usize..400).prop_map(Step::Read),
            (0u64..1_200).prop_map(|to| Step::Seek(SeekFrom::Start(to))),
            (-1_200i64..200).prop_map(|by| Step::Seek(SeekFrom::End(by))),
            (-500i64..500).prop_map(|by| Step::Seek(SeekFrom::Current(by))),
        ]
    }

    proptest! {
        /// Whatever a decoder does, it sees the same thing as in a clear, local file.
        #[test]
        fn behaves_like_a_clear_file(steps in prop::collection::vec(step(), 1..30)) {
            let body = body(1_000);
            let mut clear = io::Cursor::new(body.clone());
            let (mut source, _) = TrackSource::ogg(encrypted(&ogg_file(0.0, &body))).unwrap();
            for step in steps {
                match step {
                    Step::Read(len) => {
                        let (mut expected, mut actual) = (vec![0; len], vec![0; len]);
                        prop_assert_eq!(source.read(&mut actual)?, clear.read(&mut expected)?);
                        prop_assert_eq!(actual, expected);
                    }
                    Step::Seek(to) => {
                        prop_assert_eq!(source.seek(to).ok(), clear.seek(to).ok());
                    }
                }
            }
        }
    }
}
