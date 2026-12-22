use std::{
    fmt,
    io::{Read, Seek},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sillon_domain::{
    Device, DeviceId, EntryId, EqualizerCurve, MediaUri, PlayContext, RepeatMode, Track, TrackId,
};

use super::PortResult;

// --- Remote playback (Spotify Connect) -----------------------------------------------------

/// What a remote device should start playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayRequest {
    pub context: PlayContext,
    /// Tracks of the context. Used as a plain list when the context has no URI of its own.
    pub tracks: Vec<TrackId>,
    /// Track to start with. Must be one of `tracks` when `tracks` is not empty.
    pub start: Option<TrackId>,
    pub position: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteState {
    pub device: Device,
    pub track: Option<Track>,
    pub context: Option<PlayContext>,
    pub position: Duration,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

/// Controls whichever device is playing for this account.
pub trait RemotePlayer: Send + Sync {
    /// `Ok(None)` when nothing is active.
    fn state(&self) -> PortResult<Option<RemoteState>>;
    fn devices(&self) -> PortResult<Vec<Device>>;
    fn upcoming(&self) -> PortResult<Vec<Track>>;
    fn transfer(&self, device: &DeviceId, play: bool) -> PortResult<()>;
    fn play(&self, request: &PlayRequest) -> PortResult<()>;
    fn resume(&self) -> PortResult<()>;
    fn pause(&self) -> PortResult<()>;
    fn next(&self) -> PortResult<()>;
    fn previous(&self) -> PortResult<()>;
    fn seek(&self, position: Duration) -> PortResult<()>;
    fn set_shuffle(&self, on: bool) -> PortResult<()>;
    fn set_repeat(&self, mode: RepeatMode) -> PortResult<()>;
    fn set_volume(&self, percent: u8) -> PortResult<()>;
    fn enqueue(&self, track: &MediaUri) -> PortResult<()>;
}

// --- In-app playback -----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioQuality {
    /// About 96 kbit/s.
    Low,
    /// About 160 kbit/s.
    #[default]
    Normal,
    /// About 320 kbit/s.
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamFormat {
    OggVorbis,
    Mp3,
    Flac,
    Wav,
}

/// Seekable bytes of one encoded track. Reads may block on the network.
pub trait StreamSource: Read + Seek + Send + Sync {
    fn len(&self) -> Option<u64>;

    fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }
}

pub struct TrackStream {
    pub source: Box<dyn StreamSource>,
    pub format: StreamFormat,
    /// Loudness correction measured by the service, in dB. Applied when normalization is on.
    pub normalization_gain_db: Option<f32>,
}

impl fmt::Debug for TrackStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrackStream")
            .field("format", &self.format)
            .field("normalization_gain_db", &self.normalization_gain_db)
            .finish_non_exhaustive()
    }
}

/// Opens tracks for in-app playback.
pub trait TrackStreams: Send + Sync {
    /// `Err(NativePlaybackRefused)` when the account gets no audio key: the caller switches to
    /// remote playback. There is deliberately no other way to obtain a key.
    fn open(&self, id: &TrackId, quality: AudioQuality) -> PortResult<TrackStream>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub quality: AudioQuality,
    /// Overlap between tracks, 0 to 12 s. Zero means gapless.
    pub crossfade: Duration,
    pub normalize: bool,
    pub mono: bool,
    pub equalizer: EqualizerCurve,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            quality: AudioQuality::default(),
            crossfade: Duration::ZERO,
            normalize: true,
            mono: false,
            equalizer: EqualizerCurve::flat(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// `entry` is now what the user hears, from `position`.
    Started {
        entry: EntryId,
        position: Duration,
    },
    /// Sent about four times a second while playing.
    Position {
        entry: EntryId,
        position: Duration,
    },
    Buffering {
        entry: EntryId,
    },
    Paused {
        position: Duration,
    },
    /// Time to call [`AudioEngine::prepare`] with what comes after `entry`.
    NextNeeded {
        entry: EntryId,
    },
    /// `entry` played to its end and nothing was prepared.
    Finished {
        entry: EntryId,
    },
    /// `entry`, declared with [`AudioEngine::prepare`], cannot follow the current one, which goes
    /// on. It may be the same entry, on repeat.
    NextFailed {
        entry: EntryId,
        error: super::PortError,
    },
    /// `entry` could not be played. `error` tells whether to skip it or to change engine.
    Failed {
        entry: EntryId,
        error: super::PortError,
    },
}

pub type EngineEventSink = Arc<dyn Fn(EngineEvent) + Send + Sync>;

/// Decodes and outputs audio on this device. Commands return at once; results arrive as events.
pub trait AudioEngine: Send + Sync {
    /// Replaces whatever is playing.
    fn load(&self, entry: EntryId, track: TrackId, position: Duration, play: bool);
    /// Declares what follows the current entry (`None`: nothing). Replaces an earlier declaration.
    fn prepare(&self, next: Option<(EntryId, TrackId)>);
    fn play(&self);
    fn pause(&self);
    fn stop(&self);
    fn seek(&self, position: Duration);
    /// 0.0..=1.0, perceptual.
    fn set_volume(&self, volume: f32);
    fn configure(&self, settings: &AudioSettings);
}
