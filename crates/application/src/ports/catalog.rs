use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sillon_domain::{
    Album, AlbumId, Artist, ArtistId, Lyrics, MediaUri, Playlist, PlaylistId, Track, TrackId,
};

use super::PortResult;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumDetail {
    pub album: Album,
    /// Complete and in disc/track order.
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub artist: Artist,
    /// Newest first, without duplicates.
    pub albums: Vec<Album>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    /// `None` when the service hides the content (playlists of other people). It can still be
    /// played as a whole on a remote device.
    pub tracks: Option<Vec<Track>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.artists.is_empty()
            && self.albums.is_empty()
            && self.playlists.is_empty()
    }
}

/// Zero-based page of search results. The service serves at most ten items per kind and page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchPage(pub u16);

/// Read access to the whole catalog.
pub trait Catalog: Send + Sync {
    fn search(&self, query: &str, page: SearchPage) -> PortResult<SearchResults>;
    fn track(&self, id: &TrackId) -> PortResult<Track>;
    fn album(&self, id: &AlbumId) -> PortResult<AlbumDetail>;
    fn artist(&self, id: &ArtistId) -> PortResult<ArtistDetail>;
    fn playlist(&self, id: &PlaylistId) -> PortResult<PlaylistDetail>;
}

/// Artist facts the public Web API no longer serves.
pub trait ArtistInsights: Send + Sync {
    fn popular_tracks(&self, artist: &Artist) -> PortResult<Vec<Track>>;
    fn related_artists(&self, id: &ArtistId) -> PortResult<Vec<Artist>>;
}

pub trait LyricsProvider: Send + Sync {
    /// `Ok(None)` when the track simply has no lyrics.
    fn lyrics(&self, id: &TrackId) -> PortResult<Option<Arc<Lyrics>>>;
}

pub trait RadioProvider: Send + Sync {
    /// Tracks similar to `seed`, best first, without the seed itself.
    fn similar_tracks(&self, seed: &MediaUri) -> PortResult<Vec<Track>>;
}
