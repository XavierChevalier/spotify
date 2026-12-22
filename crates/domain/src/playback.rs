//! Playback vocabulary shared by every engine.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{AlbumId, ArtistId, DeviceId, MediaUri, PlaylistId, TrackId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Off,
    /// Repeat the whole context.
    All,
    /// Repeat the current track.
    One,
}

impl RepeatMode {
    /// Order of the repeat button: off, all, one, off…
    #[must_use]
    pub const fn cycled(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// Where the tracks being played come from. Drives "Playing from …" and what follows.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayContext {
    Album(AlbumId),
    Playlist(PlaylistId),
    Artist(ArtistId),
    LikedTracks,
    /// Tracks similar to a seed.
    Radio(TrackId),
    /// A plain list with no page of its own (search results, recently played…).
    Tracks,
}

impl PlayContext {
    /// The resource a remote player can be asked to play as a whole, when there is one.
    pub fn uri(&self) -> Option<MediaUri> {
        match self {
            Self::Album(id) => Some(MediaUri::Album(id.clone())),
            Self::Playlist(id) => Some(MediaUri::Playlist(id.clone())),
            Self::Artist(id) => Some(MediaUri::Artist(id.clone())),
            Self::LikedTracks | Self::Radio(_) | Self::Tracks => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    Phone,
    Computer,
    Speaker,
    Tv,
    Car,
    #[default]
    Other,
}

/// Something that can play music for this account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    pub name: Arc<str>,
    pub kind: DeviceKind,
    pub active: bool,
    /// 0..=100, `None` when the device does not expose its volume.
    pub volume: Option<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_cycles_through_every_mode_and_back() {
        let modes = [RepeatMode::Off, RepeatMode::All, RepeatMode::One];
        for (i, mode) in modes.iter().enumerate() {
            assert_eq!(mode.cycled(), modes[(i + 1) % 3]);
        }
    }

    #[test]
    fn only_contexts_with_a_page_have_a_uri() {
        assert_eq!(PlayContext::Album("a".into()).uri().unwrap().to_string(), "spotify:album:a");
        assert_eq!(PlayContext::LikedTracks.uri(), None);
        assert_eq!(PlayContext::Radio("t".into()).uri(), None);
    }
}
