//! The music domain of Sillon.
//!
//! Everything here is pure: no I/O, no clock, no randomness, no framework. Inputs that vary (time,
//! random seeds) are passed in, which keeps every rule testable in microseconds.

#![cfg_attr(test, allow(clippy::float_cmp))]

mod catalog;
mod equalizer;
mod id;
mod lyrics;
mod playback;
mod queue;
mod text;

pub use catalog::{
    Album, AlbumKind, AlbumRef, Artist, ArtistRef, Artwork, ArtworkVariant, Playlist, Track,
    UserProfile, UserRef,
};
pub use equalizer::{EQ_BANDS_HZ, EQ_MAX_GAIN_DB, EqPreset, EqualizerCurve};
pub use id::{AlbumId, ArtistId, DeviceId, MediaUri, PlaylistId, TrackId, UriParseError, UserId};
pub use lyrics::{LyricLine, Lyrics};
pub use playback::{Device, DeviceKind, PlayContext, RepeatMode};
pub use queue::{EntryId, PlayQueue, QueueEntry, QueueSnapshot, SkipReason};
pub use text::{MatchQuality, match_quality, normalize};
