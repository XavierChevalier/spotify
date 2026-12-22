//! Catalog entities: what music is, independently of where it comes from.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{AlbumId, ArtistId, MediaUri, PlaylistId, TrackId, UserId};

/// One rendition of a picture. `width` is in pixels; `None` when the source does not say.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtworkVariant {
    pub url: Arc<str>,
    pub width: Option<u32>,
}

/// A picture available in several sizes. May be empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Artwork {
    variants: Vec<ArtworkVariant>,
}

impl Artwork {
    pub fn new(variants: impl IntoIterator<Item = ArtworkVariant>) -> Self {
        Self { variants: variants.into_iter().collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.variants.is_empty()
    }

    /// URL of the smallest rendition at least `pixels` wide, else of the widest one.
    ///
    /// Renditions of unknown width are only used when nothing better exists.
    pub fn url_for(&self, pixels: u32) -> Option<&Arc<str>> {
        let known = || self.variants.iter().filter_map(|v| Some((v.width?, &v.url)));
        known()
            .filter(|(width, _)| *width >= pixels)
            .min_by_key(|(width, _)| *width)
            .or_else(|| known().max_by_key(|(width, _)| *width))
            .map(|(_, url)| url)
            .or_else(|| self.variants.first().map(|v| &v.url))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub id: ArtistId,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlbumRef {
    pub id: AlbumId,
    pub title: Arc<str>,
    pub artwork: Artwork,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UserRef {
    pub id: UserId,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: UserId,
    pub name: Arc<str>,
    pub artwork: Artwork,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub title: Arc<str>,
    pub artists: Vec<ArtistRef>,
    pub album: AlbumRef,
    pub duration: Duration,
    pub disc: u16,
    pub number: u16,
    pub explicit: bool,
    /// `false` when the track is not available to this account (market, removed…).
    pub playable: bool,
}

impl Track {
    pub fn uri(&self) -> MediaUri {
        MediaUri::Track(self.id.clone())
    }

    /// Artist names joined for display, e.g. `"Ana, Bo"`.
    pub fn artist_line(&self) -> String {
        join_names(&self.artists)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlbumKind {
    #[default]
    Album,
    Single,
    Compilation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub id: AlbumId,
    pub title: Arc<str>,
    pub artists: Vec<ArtistRef>,
    pub artwork: Artwork,
    pub kind: AlbumKind,
    pub release_year: Option<u16>,
    pub total_tracks: u32,
}

impl Album {
    pub fn uri(&self) -> MediaUri {
        MediaUri::Album(self.id.clone())
    }

    pub fn artist_line(&self) -> String {
        join_names(&self.artists)
    }

    pub fn reference(&self) -> AlbumRef {
        AlbumRef {
            id: self.id.clone(),
            title: Arc::clone(&self.title),
            artwork: self.artwork.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub id: ArtistId,
    pub name: Arc<str>,
    pub artwork: Artwork,
}

impl Artist {
    pub fn uri(&self) -> MediaUri {
        MediaUri::Artist(self.id.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: Arc<str>,
    pub description: Arc<str>,
    pub owner: UserRef,
    pub artwork: Artwork,
    pub total_tracks: u32,
    pub collaborative: bool,
    /// Changes whenever the content changes: lets caches detect staleness without downloading.
    pub snapshot: Arc<str>,
}

impl Playlist {
    pub fn uri(&self) -> MediaUri {
        MediaUri::Playlist(self.id.clone())
    }

    /// Whether `user` may add, remove and reorder tracks.
    pub fn is_editable_by(&self, user: &UserId) -> bool {
        self.collaborative || self.owner.id == *user
    }
}

fn join_names(artists: &[ArtistRef]) -> String {
    let mut line = String::new();
    for artist in artists {
        if !line.is_empty() {
            line.push_str(", ");
        }
        line.push_str(&artist.name);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artwork(widths: &[Option<u32>]) -> Artwork {
        Artwork::new(widths.iter().enumerate().map(|(i, width)| ArtworkVariant {
            url: format!("{}-{i}", width.map_or("unknown".into(), |w| w.to_string())).into(),
            width: *width,
        }))
    }

    #[test]
    fn artwork_picks_the_smallest_rendition_that_is_large_enough() {
        let art = artwork(&[Some(640), Some(300), Some(64)]);
        assert_eq!(art.url_for(64).unwrap().as_ref(), "64-2");
        assert_eq!(art.url_for(65).unwrap().as_ref(), "300-1");
        assert_eq!(art.url_for(301).unwrap().as_ref(), "640-0");
    }

    #[test]
    fn artwork_falls_back_to_the_widest_then_to_an_unknown_width() {
        assert_eq!(artwork(&[Some(64), Some(300)]).url_for(1000).unwrap().as_ref(), "300-1");
        assert_eq!(artwork(&[None]).url_for(100).unwrap().as_ref(), "unknown-0");
        assert_eq!(artwork(&[None, Some(64)]).url_for(100).unwrap().as_ref(), "64-1");
        assert_eq!(Artwork::default().url_for(100), None);
    }

    #[test]
    fn playlist_is_editable_by_its_owner_or_when_collaborative() {
        let mut playlist = Playlist {
            id: "p".into(),
            name: "Mine".into(),
            description: "".into(),
            owner: UserRef { id: "ana".into(), name: "Ana".into() },
            artwork: Artwork::default(),
            total_tracks: 0,
            collaborative: false,
            snapshot: "1".into(),
        };
        assert!(playlist.is_editable_by(&"ana".into()));
        assert!(!playlist.is_editable_by(&"bo".into()));
        playlist.collaborative = true;
        assert!(playlist.is_editable_by(&"bo".into()));
    }

    #[test]
    fn artist_line_joins_names() {
        let artist = |name: &str| ArtistRef { id: name.into(), name: name.into() };
        assert_eq!(join_names(&[artist("Ana"), artist("Bo")]), "Ana, Bo");
        assert_eq!(join_names(&[]), "");
    }
}
