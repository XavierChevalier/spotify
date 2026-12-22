use sillon_domain::{Album, Artist, MediaUri, Playlist, PlaylistId, Track, UserProfile};

use super::PortResult;

/// Opaque position in a listing, handed back to fetch what follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<Cursor>,
    /// Size of the whole listing when the service tells it.
    pub total: Option<u32>,
}

/// The library of the signed-in user, most recently added first.
pub trait RemoteLibrary: Send + Sync {
    fn profile(&self) -> PortResult<UserProfile>;
    fn liked_tracks(&self, cursor: Option<&Cursor>) -> PortResult<Page<Track>>;
    fn saved_albums(&self, cursor: Option<&Cursor>) -> PortResult<Page<Album>>;
    fn followed_artists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Artist>>;
    fn playlists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Playlist>>;

    /// Likes tracks, saves albums, follows artists and playlists. Idempotent.
    fn add(&self, uris: &[MediaUri]) -> PortResult<()>;
    /// Reverse of [`add`](Self::add). Removing a playlist the user owns deletes it.
    fn remove(&self, uris: &[MediaUri]) -> PortResult<()>;
    /// One answer per URI, in order.
    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>>;
}

pub trait PlaylistEditor: Send + Sync {
    fn create(&self, name: &str, description: &str) -> PortResult<Playlist>;
    fn update_details(&self, id: &PlaylistId, name: &str, description: &str) -> PortResult<()>;
    fn append(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()>;
    /// Removes every occurrence of the tracks.
    fn remove(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()>;
    /// Moves the track at `from` so that it ends up at index `to`.
    fn move_track(&self, id: &PlaylistId, from: usize, to: usize) -> PortResult<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeRange {
    /// About four weeks.
    Short,
    /// About six months.
    Medium,
    /// About a year.
    Long,
}

/// What the user has been listening to.
pub trait History: Send + Sync {
    /// Most recent first.
    fn recently_played(&self) -> PortResult<Vec<Track>>;
    fn top_tracks(&self, range: TimeRange) -> PortResult<Vec<Track>>;
    fn top_artists(&self, range: TimeRange) -> PortResult<Vec<Artist>>;
}
