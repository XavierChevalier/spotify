//! Invented music for tests. Any resemblance to a real catalog is accidental.

use std::{sync::Arc, time::Duration};

use sillon_domain::{
    Album, AlbumKind, AlbumRef, Artist, ArtistRef, Artwork, ArtworkVariant, Device, DeviceKind,
    EntryId, Playlist, QueueEntry, Track, UserProfile, UserRef,
};

/// Length of every sample track.
pub const TRACK_DURATION: Duration = Duration::from_mins(3);

/// Three sizes under a host that does not exist.
pub fn artwork(id: &str) -> Artwork {
    Artwork::new([640, 300, 64].map(|width| ArtworkVariant {
        url: format!("https://img.test/{id}/{width}").into(),
        width: Some(width),
    }))
}

/// A playable track. Its album is `album-<id>` and its artist `artist-<id>`.
pub fn track(id: &str) -> Track {
    Track {
        id: id.into(),
        title: format!("Track {id}").into(),
        artists: vec![ArtistRef {
            id: format!("artist-{id}").as_str().into(),
            name: format!("Artist {id}").into(),
        }],
        album: AlbumRef {
            id: format!("album-{id}").as_str().into(),
            title: format!("Album {id}").into(),
            artwork: artwork(id),
        },
        duration: TRACK_DURATION,
        disc: 1,
        number: 1,
        explicit: false,
        playable: true,
    }
}

/// `tracks("a b c")`: one track per word.
pub fn tracks(ids: &str) -> Vec<Track> {
    ids.split_whitespace().map(track).collect()
}

pub fn entry(id: u64, track_id: &str) -> QueueEntry {
    QueueEntry { id: EntryId(id), track: Arc::new(track(track_id)), manual: false }
}

pub fn album(id: &str) -> Album {
    Album {
        id: id.into(),
        title: format!("Album {id}").into(),
        artists: vec![ArtistRef { id: "ana".into(), name: "Ana".into() }],
        artwork: artwork(id),
        kind: AlbumKind::Album,
        release_year: Some(2020),
        total_tracks: 10,
    }
}

pub fn artist(id: &str) -> Artist {
    Artist { id: id.into(), name: format!("Artist {id}").into(), artwork: artwork(id) }
}

/// A playlist owned by [`user`].
pub fn playlist(id: &str) -> Playlist {
    Playlist {
        id: id.into(),
        name: format!("Playlist {id}").into(),
        description: "".into(),
        owner: UserRef { id: "me".into(), name: "Me".into() },
        artwork: artwork(id),
        total_tracks: 0,
        collaborative: false,
        snapshot: "1".into(),
    }
}

pub fn user() -> UserProfile {
    UserProfile { id: "me".into(), name: "Me".into(), artwork: Artwork::default() }
}

pub fn device(id: &str) -> Device {
    Device {
        id: id.into(),
        name: format!("Device {id}").into(),
        kind: DeviceKind::Speaker,
        active: true,
        volume: Some(50),
    }
}
