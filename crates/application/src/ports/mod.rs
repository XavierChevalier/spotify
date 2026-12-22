//! Ports: what the use cases need from the outside world.
//!
//! Traits are small on purpose (interface segregation): an adapter implements what it can really
//! do, and a use case asks only for what it uses. Every method blocks; callers run them through a
//! [`JobRunner`] when they may be slow.

mod auth;
mod catalog;
mod library;
mod platform;
mod player;
mod storage;

pub use auth::{
    AccessToken, AccessTokens, AuthorizationGrant, AuthorizationScope, IdentityProvider,
    IdentityProviders, NativeLogin, NativeSession, RedirectListener, Secret,
};
pub use catalog::{
    AlbumDetail, ArtistDetail, ArtistInsights, Catalog, LyricsProvider, PlaylistDetail,
    RadioProvider, SearchPage, SearchResults,
};
pub use library::{Cursor, History, Page, PlaylistEditor, RemoteLibrary, TimeRange};
pub use platform::{
    ArtworkFiles, ArtworkSource, BrowserLauncher, Clock, Entropy, Job, JobRunner, MediaCommand,
    MediaSession, MediaSessionState, PlayerAppLauncher, SessionActivity,
};
pub use player::{
    AudioEngine, AudioQuality, AudioSettings, EngineEvent, EngineEventSink, PlayRequest,
    RemotePlayer, RemoteState, StreamFormat, StreamSource, TrackStream, TrackStreams,
};
pub use storage::{LibraryCache, LibraryKind, PageCache, SecretStore, StateStore};

use std::time::Duration;

/// Why a port could not do its job, in terms the use cases can act on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PortError {
    #[error("no network connection")]
    Offline,
    /// The session expired or was revoked: the user has to sign in again.
    #[error("not signed in")]
    Unauthorized,
    #[error("a Premium account is required")]
    PremiumRequired,
    #[error("too many requests, retry in {retry_after:?}")]
    RateLimited { retry_after: Duration },
    #[error("not found")]
    NotFound,
    /// Understood but refused: e.g. the content of a playlist the user does not own.
    #[error("access denied")]
    Forbidden,
    /// The adapter does not offer this at all. Callers hide the feature.
    #[error("not supported")]
    Unsupported,
    #[error("no active playback device")]
    NoActiveDevice,
    /// The service refuses to let this account stream inside Sillon (no audio key).
    #[error("native playback is not available for this account")]
    NativePlaybackRefused,
    #[error("storage failure: {0}")]
    Storage(String),
    /// Unexpected answer. The text is for logs only and never holds a secret.
    #[error("protocol failure: {0}")]
    Protocol(String),
}

impl PortError {
    /// Whether trying the same call again later can succeed without the user doing anything.
    pub const fn is_transient(&self) -> bool {
        matches!(self, Self::Offline | Self::RateLimited { .. })
    }
}

pub type PortResult<T> = Result<T, PortError>;
