//! From the domain to what is drawn: rows, cards, durations.

use std::{sync::Arc, time::Duration};

use sillon_application::library::{HomeItem, MediaItem};
use sillon_domain::{Album, AlbumKind, Artist, Artwork, Device, Playlist, Track, TrackId};

use crate::{Card, CardShape, DeviceRow, Subtitle, TrackRow, TrackState};

/// Pixels wanted for a picture in a row or a card. Both take the same rendition, downloaded once.
const SMALL: u32 = 300;
/// Pixels wanted for the picture of a page or of the player.
const LARGE: u32 = 640;

pub fn small(artwork: &Artwork) -> Option<Arc<str>> {
    artwork.url_for(SMALL).cloned()
}

pub fn large(artwork: &Artwork) -> Option<Arc<str>> {
    artwork.url_for(LARGE).cloned()
}

/// "3:05", or "1:02:03" from one hour.
pub fn clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn track_row(track: &Track, liked: bool, current: Option<&TrackId>) -> TrackRow {
    let state = if current == Some(&track.id) {
        TrackState::Current
    } else if track.playable {
        TrackState::Idle
    } else {
        TrackState::Unplayable
    };
    TrackRow {
        uri: track.uri(),
        title: Arc::clone(&track.title),
        artists: track.artist_line().into(),
        artwork: small(&track.album.artwork),
        number: track.number,
        duration: clock(track.duration).into(),
        explicit: track.explicit,
        liked,
        state,
    }
}

pub fn album_card(album: &Album) -> Card {
    Card {
        uri: album.uri(),
        title: Arc::clone(&album.title),
        subtitle: album_subtitle(album),
        artwork: small(&album.artwork),
        shape: CardShape::Square,
    }
}

pub fn album_subtitle(album: &Album) -> Subtitle {
    Subtitle::Album {
        kind: album.kind,
        artists: album.artist_line().into(),
        year: album.release_year,
    }
}

pub fn artist_card(artist: &Artist) -> Card {
    Card {
        uri: artist.uri(),
        title: Arc::clone(&artist.name),
        subtitle: Subtitle::Artist,
        artwork: small(&artist.artwork),
        shape: CardShape::Round,
    }
}

pub fn playlist_card(playlist: &Playlist) -> Card {
    Card {
        uri: playlist.uri(),
        title: Arc::clone(&playlist.name),
        subtitle: playlist_subtitle(playlist),
        artwork: small(&playlist.artwork),
        shape: CardShape::Square,
    }
}

pub fn playlist_subtitle(playlist: &Playlist) -> Subtitle {
    Subtitle::Playlist { owner: Arc::clone(&playlist.owner.name) }
}

pub fn track_card(track: &Track) -> Card {
    Card {
        uri: track.uri(),
        title: Arc::clone(&track.title),
        subtitle: Subtitle::Text(track.artist_line().into()),
        artwork: small(&track.album.artwork),
        shape: CardShape::Square,
    }
}

pub fn item_card(item: &MediaItem) -> Card {
    match item {
        MediaItem::Track(track) => track_card(track),
        MediaItem::Album(album) => album_card(album),
        MediaItem::Artist(artist) => artist_card(artist),
        MediaItem::Playlist(playlist) => playlist_card(playlist),
    }
}

/// What a card of the home page stands for. The history of the service says little about albums:
/// what is missing appears once their page is open.
pub fn home_item(item: &HomeItem) -> MediaItem {
    match item {
        HomeItem::Track(track) => MediaItem::Track(track.clone()),
        HomeItem::Artist(artist) => MediaItem::Artist(artist.clone()),
        HomeItem::Playlist(playlist) => MediaItem::Playlist(playlist.clone()),
        HomeItem::Album { album, artists } => MediaItem::Album(Album {
            id: album.id.clone(),
            title: Arc::clone(&album.title),
            artists: artists.clone(),
            artwork: album.artwork.clone(),
            kind: AlbumKind::Album,
            release_year: None,
            total_tracks: 0,
        }),
    }
}

pub fn device_row(device: &Device) -> DeviceRow {
    DeviceRow {
        id: device.id.clone(),
        name: Arc::clone(&device.name),
        kind: device.kind,
        active: device.active,
    }
}

#[cfg(test)]
mod tests {
    use sillon_application::testing::sample;

    use super::*;

    #[test]
    fn durations_read_like_a_clock() {
        for (seconds, text) in
            [(0, "0:00"), (5, "0:05"), (185, "3:05"), (3_599, "59:59"), (3_723, "1:02:03")]
        {
            assert_eq!(clock(Duration::from_secs(seconds)), text);
        }
        assert_eq!(clock(Duration::from_millis(5_999)), "0:05");
    }

    #[test]
    fn the_current_track_is_marked_even_when_it_cannot_be_played_here() {
        let mut track = sample::track("a");
        assert_eq!(track_row(&track, false, None).state, TrackState::Idle);
        track.playable = false;
        assert_eq!(track_row(&track, false, Some(&"b".into())).state, TrackState::Unplayable);
        assert_eq!(track_row(&track, false, Some(&"a".into())).state, TrackState::Current);
    }

    #[test]
    fn rows_and_cards_share_the_same_picture() {
        let track = sample::track("a");
        let row = track_row(&track, true, None);
        assert_eq!(row.artwork, track_card(&track).artwork);
        assert_eq!(row.artwork.as_deref(), Some("https://img.test/a/300"));
        assert_eq!(large(&track.album.artwork).as_deref(), Some("https://img.test/a/640"));
    }
}
