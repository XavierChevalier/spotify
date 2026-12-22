//! From a track id to a stream: which version, which file, and what to do when it is damaged.

use librespot_core::{FileId, SpotifyId};
use librespot_protocol::metadata::{self, AudioFile, audio_file::Format};
use sillon_application::ports::{AudioQuality, PortError, StreamFormat, TrackStream};
use sillon_domain::{MediaUri, TrackId};

use crate::{
    error::{CallError, io_error},
    metadata::{base62, fetch, fetch_one, is_allowed_for, is_streamable},
    service::{EncryptedAudio, Service},
    source::{OpenError, TrackSource},
};

pub(crate) fn open(
    service: &dyn Service,
    id: &TrackId,
    quality: AudioQuality,
    now_ms: u64,
) -> Result<TrackStream, CallError> {
    let requested = SpotifyId::from_base62(id.as_str()).map_err(|_| PortError::NotFound)?;
    let track = streamable_version(service, id, now_ms)?;
    let file = choose_file(&track.file, quality).ok_or(PortError::NotFound)?;
    // As librespot does: the key belongs to the requested track, even for an alternative.
    let request = || service.audio(requested, file.id, file.bytes_per_second());

    let audio = request()?;
    let cached = audio.cached;
    match stream(audio, file.format) {
        Err(OpenError::Damaged) if cached => {
            service.discard_audio(file.id);
            stream(request()?, file.format)
        }
        result => result,
    }
    .map_err(|error| match error {
        OpenError::Damaged => PortError::Protocol("audio: not an Ogg stream".into()).into(),
        OpenError::Io(error) => io_error(&error).into(),
    })
}

/// The requested track, or the first of its alternatives that can be streamed.
fn streamable_version(
    service: &dyn Service,
    id: &TrackId,
    now_ms: u64,
) -> Result<metadata::Track, CallError> {
    let track: metadata::Track = fetch_one(service, &MediaUri::Track(id.clone()))?;
    let listener = service.listener();
    if !is_allowed_for(&track, &listener) {
        return Err(PortError::Forbidden.into());
    }
    if is_streamable(&track, &listener, now_ms) {
        return Ok(track);
    }
    let alternatives: Vec<_> = track
        .alternative
        .iter()
        .filter_map(|alternative| base62(alternative.gid()))
        .map(|id| MediaUri::Track(TrackId::new(id)))
        .collect();
    fetch::<metadata::Track>(service, &alternatives)?
        .into_iter()
        .find(|alternative| is_streamable(alternative, &listener, now_ms))
        .ok_or_else(|| PortError::NotFound.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChosenFile {
    id: FileId,
    format: Format,
}

impl ChosenFile {
    /// Nominal rate, from which librespot derives how much to download ahead.
    const fn bytes_per_second(self) -> usize {
        let kilobits = match self.format {
            Format::OGG_VORBIS_96 | Format::MP3_96 => 96,
            Format::MP3_256 => 256,
            Format::OGG_VORBIS_320 | Format::MP3_320 => 320,
            _ => 160,
        };
        kilobits * 1024 / 8
    }
}

/// The closest file to `quality`, in librespot's order: at equal quality, Ogg before MP3.
fn choose_file(files: &[AudioFile], quality: AudioQuality) -> Option<ChosenFile> {
    use Format::{
        MP3_96, MP3_160, MP3_256, MP3_320, OGG_VORBIS_96, OGG_VORBIS_160, OGG_VORBIS_320,
    };
    let preference = match quality {
        AudioQuality::Low => {
            [OGG_VORBIS_96, MP3_96, OGG_VORBIS_160, MP3_160, MP3_256, OGG_VORBIS_320, MP3_320]
        }
        AudioQuality::Normal => {
            [OGG_VORBIS_160, MP3_160, OGG_VORBIS_96, MP3_96, MP3_256, OGG_VORBIS_320, MP3_320]
        }
        AudioQuality::High => {
            [OGG_VORBIS_320, MP3_320, MP3_256, OGG_VORBIS_160, MP3_160, OGG_VORBIS_96, MP3_96]
        }
    };
    // Not `file.format()`: it reads formats missing from the protocol file as Vorbis 96.
    let is = |file: &AudioFile, format| file.format.is_some_and(|f| f.enum_value() == Ok(format));
    preference.into_iter().find_map(|format| {
        let file = files.iter().find(|file| is(file, format))?;
        Some(ChosenFile { id: file.into(), format })
    })
}

fn stream(audio: EncryptedAudio, format: Format) -> Result<TrackStream, OpenError> {
    let (source, format, normalization_gain_db) = match format {
        Format::OGG_VORBIS_96 | Format::OGG_VORBIS_160 | Format::OGG_VORBIS_320 => {
            let (source, gain) = TrackSource::ogg(audio)?;
            (source, StreamFormat::OggVorbis, gain)
        }
        _ => (TrackSource::plain(audio), StreamFormat::Mp3, None),
    };
    Ok(TrackStream { source: Box::new(source), format, normalization_gain_db })
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::testing::{FakeService, NOW_MS, file, gid, id, ogg_file, playable_track};

    const OGG: &[u8] = b"OggS invented audio";

    fn read(stream: &mut TrackStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        stream.source.read_to_end(&mut bytes).unwrap();
        bytes
    }

    fn open_normal(service: &FakeService, track: u8) -> Result<TrackStream, CallError> {
        open(service, &id(track), AudioQuality::Normal, NOW_MS)
    }

    #[test]
    fn the_file_closest_to_the_quality_is_chosen() {
        use Format::{
            AAC_24, FLAC_FLAC, MP3_96, MP3_256, MP3_320, OGG_VORBIS_96, OGG_VORBIS_160,
            OGG_VORBIS_320,
        };
        let every_ogg = [OGG_VORBIS_96, OGG_VORBIS_160, OGG_VORBIS_320, MP3_320];
        for (available, quality, expected) in [
            (&every_ogg[..], AudioQuality::Low, Some(OGG_VORBIS_96)),
            (&every_ogg, AudioQuality::Normal, Some(OGG_VORBIS_160)),
            (&every_ogg, AudioQuality::High, Some(OGG_VORBIS_320)),
            (&[OGG_VORBIS_96, MP3_320], AudioQuality::High, Some(MP3_320)),
            (&[OGG_VORBIS_320, MP3_96], AudioQuality::Normal, Some(MP3_96)),
            (&[MP3_256, OGG_VORBIS_320], AudioQuality::Low, Some(MP3_256)),
            (&[AAC_24, FLAC_FLAC], AudioQuality::High, None),
            (&[], AudioQuality::Normal, None),
        ] {
            let files: Vec<_> = available.iter().map(|format| file(1, *format)).collect();
            let chosen = choose_file(&files, quality).map(|file| file.format);
            assert_eq!(chosen, expected, "{quality:?} among {available:?}");
        }
    }

    #[test]
    fn a_file_of_unknown_format_is_ignored() {
        let mut undocumented = file(1, Format::OGG_VORBIS_96);
        undocumented.format = Some(protobuf::EnumOrUnknown::from_i32(10));
        let mut unspecified = file(1, Format::OGG_VORBIS_96);
        unspecified.format = None;
        assert_eq!(choose_file(&[undocumented, unspecified], AudioQuality::Low), None);
    }

    #[test]
    fn an_ogg_track_opens_with_its_gain() {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[file(9, Format::OGG_VORBIS_160)]));
        service.add_audio(9, &ogg_file(-4.5, OGG));
        let mut stream = open_normal(&service, 1).unwrap();
        assert_eq!(stream.format, StreamFormat::OggVorbis);
        assert_eq!(stream.normalization_gain_db, Some(-4.5));
        assert_eq!(read(&mut stream), OGG);
    }

    #[test]
    fn an_mp3_track_opens_whole_and_without_gain() {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[file(9, Format::MP3_160)]));
        service.add_audio(9, b"invented frames");
        let mut stream = open_normal(&service, 1).unwrap();
        assert_eq!(stream.format, StreamFormat::Mp3);
        assert_eq!(stream.normalization_gain_db, None);
        assert_eq!(read(&mut stream), b"invented frames");
    }

    #[test]
    fn a_track_without_files_plays_through_its_first_streamable_alternative() {
        let service = FakeService::default();
        let mut track = playable_track(1, &[]);
        track.alternative =
            [2, 3].map(|n| metadata::Track { gid: Some(gid(n)), ..Default::default() }).to_vec();
        service.add_track(&track);
        service.add_track(&playable_track(2, &[]));
        service.add_track(&playable_track(3, &[file(9, Format::OGG_VORBIS_160)]));
        service.add_audio(9, &ogg_file(0.0, OGG));
        assert_eq!(read(&mut open_normal(&service, 1).unwrap()), OGG);
        let requested = SpotifyId::from_raw(&gid(1)).unwrap();
        assert_eq!(*service.keys_requested.lock(), [requested]);
    }

    #[test]
    fn a_track_that_cannot_be_streamed_says_why() {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[]));
        let mut explicit = playable_track(2, &[file(9, Format::OGG_VORBIS_160)]);
        explicit.set_explicit(true);
        service.add_track(&explicit);
        service.listener.lock().explicit_allowed = false;

        let error = |id: &TrackId| {
            open(&service, id, AudioQuality::Normal, NOW_MS).err().map(|error| error.error)
        };
        assert_eq!(error(&id(1)), Some(PortError::NotFound), "no file");
        assert_eq!(error(&id(2)), Some(PortError::Forbidden), "filtered by the account");
        assert_eq!(error(&id(7)), Some(PortError::NotFound), "unknown to the service");
        assert_eq!(error(&"short".into()), Some(PortError::NotFound), "not an id");
    }

    #[test]
    fn a_damaged_local_copy_is_downloaded_again() {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[file(9, Format::OGG_VORBIS_160)]));
        service.add_audio(9, &ogg_file(0.0, OGG));
        service.cache_audio(9, b"cut short");
        assert_eq!(read(&mut open_normal(&service, 1).unwrap()), OGG);
    }

    #[test]
    fn audio_the_key_does_not_open_is_an_error_and_never_noise() {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[file(9, Format::OGG_VORBIS_160)]));
        service.add_audio(9, &[7; 4_000]);
        let error = open_normal(&service, 1).unwrap_err();
        assert!(matches!(error.error, PortError::Protocol(_)), "{error:?}");
    }
}
