use sillon_domain::{Album, Artist, MediaUri, Playlist, Track};

use super::{PortResult, Secret, catalog::SearchResults};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryKind {
    LikedTracks,
    Albums,
    Artists,
    Playlists,
}

/// Local copy of the user's library: what makes start-up, browsing and search instant.
///
/// Listings keep the order they were written in (most recently added first).
pub trait LibraryCache: Send + Sync {
    fn liked_tracks(&self) -> PortResult<Vec<Track>>;
    fn albums(&self) -> PortResult<Vec<Album>>;
    fn artists(&self) -> PortResult<Vec<Artist>>;
    fn playlists(&self) -> PortResult<Vec<Playlist>>;

    /// Atomically replaces a whole listing.
    fn replace_liked_tracks(&self, tracks: &[Track]) -> PortResult<()>;
    fn replace_albums(&self, albums: &[Album]) -> PortResult<()>;
    fn replace_artists(&self, artists: &[Artist]) -> PortResult<()>;
    fn replace_playlists(&self, playlists: &[Playlist]) -> PortResult<()>;

    /// Inserts at the top, or moves there when already present.
    fn put_track(&self, track: &Track) -> PortResult<()>;
    fn put_album(&self, album: &Album) -> PortResult<()>;
    fn put_artist(&self, artist: &Artist) -> PortResult<()>;
    fn put_playlist(&self, playlist: &Playlist) -> PortResult<()>;
    fn remove(&self, uri: &MediaUri) -> PortResult<()>;

    /// One answer per URI, in order.
    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>>;

    /// Accent-insensitive prefix search over the library, best match first, `limit` per kind.
    fn search(&self, query: &str, limit: usize) -> PortResult<SearchResults>;

    /// Forgets everything (sign-out).
    fn clear(&self) -> PortResult<()>;
}

/// Bounded cache of catalog pages, as serialized text. Evicts the least recently used.
pub trait PageCache: Send + Sync {
    /// The value and its age in milliseconds, given the current time.
    fn get(&self, key: &str, now_ms: u64) -> PortResult<Option<(String, u64)>>;
    fn put(&self, key: &str, value: &str, now_ms: u64) -> PortResult<()>;
    fn clear(&self) -> PortResult<()>;
}

/// Small non-sensitive values that outlive the process: settings, last queue, recent searches.
pub trait StateStore: Send + Sync {
    fn load(&self, key: &str) -> PortResult<Option<String>>;
    fn save(&self, key: &str, value: &str) -> PortResult<()>;
    fn delete(&self, key: &str) -> PortResult<()>;
}

/// Encrypted storage backed by the platform (Android Keystore).
pub trait SecretStore: Send + Sync {
    fn load(&self, key: &str) -> PortResult<Option<Secret>>;
    fn save(&self, key: &str, value: &Secret) -> PortResult<()>;
    fn delete(&self, key: &str) -> PortResult<()>;
}
