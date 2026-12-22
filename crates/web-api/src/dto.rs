//! The JSON of the service, as it comes. Every field may be missing or null.

use std::sync::Arc;

use serde::{Deserialize, de::IgnoredAny};
use sillon_domain::{AlbumId, ArtistId, DeviceId, PlaylistId, TrackId, UserId};

/// A page of a listing. Playlists without content have the size only.
#[derive(Deserialize)]
pub(crate) struct ListingDto<T> {
    pub items: Option<Vec<Option<T>>>,
    pub next: Option<IgnoredAny>,
    pub total: Option<u32>,
    pub cursors: Option<CursorsDto>,
}

#[derive(Deserialize)]
pub(crate) struct CursorsDto {
    pub after: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub url: Option<Arc<str>>,
    pub width: Option<u32>,
}

pub(crate) type Images = Option<Vec<ImageDto>>;

#[derive(Deserialize)]
pub(crate) struct ArtistDto {
    pub id: Option<ArtistId>,
    pub name: Option<Arc<str>>,
    pub images: Images,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ItemKind {
    Track,
    #[serde(other)]
    Unsupported,
}

#[derive(Deserialize)]
pub(crate) struct TrackDto {
    pub id: Option<TrackId>,
    pub name: Option<Arc<str>>,
    #[serde(rename = "type")]
    pub kind: Option<ItemKind>,
    pub artists: Option<Vec<ArtistDto>>,
    pub album: Option<AlbumDto>,
    pub duration_ms: Option<u64>,
    pub disc_number: Option<u16>,
    pub track_number: Option<u16>,
    pub explicit: Option<bool>,
    pub is_playable: Option<bool>,
    pub restrictions: Option<IgnoredAny>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AlbumType {
    Single,
    Compilation,
    #[serde(other)]
    Album,
}

#[derive(Deserialize)]
pub(crate) struct AlbumDto {
    pub id: Option<AlbumId>,
    pub name: Option<Arc<str>>,
    pub artists: Option<Vec<ArtistDto>>,
    pub images: Images,
    pub album_type: Option<AlbumType>,
    pub release_date: Option<String>,
    pub total_tracks: Option<u32>,
    pub tracks: Option<ListingDto<TrackDto>>,
}

#[derive(Deserialize)]
pub(crate) struct UserDto {
    pub id: Option<UserId>,
    pub display_name: Option<Arc<str>>,
    pub images: Images,
}

#[derive(Deserialize)]
pub(crate) struct PlaylistDto {
    pub id: Option<PlaylistId>,
    pub name: Option<Arc<str>>,
    pub description: Option<String>,
    pub owner: Option<UserDto>,
    pub images: Images,
    pub collaborative: Option<bool>,
    pub snapshot_id: Option<Arc<str>>,
    pub items: Option<ListingDto<EntryDto>>,
    /// Name of `items` until 2026. Not a serde alias: some answers have both.
    pub tracks: Option<ListingDto<EntryDto>>,
}

/// A track inside a playlist, the liked tracks or the history.
#[derive(Deserialize)]
pub(crate) struct EntryDto {
    pub item: Option<TrackDto>,
    /// Name of `item` until 2026, still used outside playlists. Some answers have both.
    pub track: Option<TrackDto>,
}

#[derive(Deserialize)]
pub(crate) struct SavedAlbumDto {
    pub album: Option<AlbumDto>,
}

#[derive(Deserialize)]
pub(crate) struct FollowingDto {
    pub artists: ListingDto<ArtistDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub tracks: Option<ListingDto<TrackDto>>,
    pub artists: Option<ListingDto<ArtistDto>>,
    pub albums: Option<ListingDto<AlbumDto>>,
    pub playlists: Option<ListingDto<PlaylistDto>>,
}

#[derive(Deserialize)]
pub(crate) struct DeviceDto {
    pub id: Option<DeviceId>,
    pub name: Option<Arc<str>>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub is_active: Option<bool>,
    pub is_restricted: Option<bool>,
    pub volume_percent: Option<u32>,
}

#[derive(Deserialize)]
pub(crate) struct DevicesDto {
    pub devices: Option<Vec<Option<DeviceDto>>>,
}

#[derive(Deserialize)]
pub(crate) struct QueueDto {
    pub queue: Option<Vec<Option<TrackDto>>>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RepeatDto {
    Track,
    Context,
    #[serde(other)]
    Off,
}

#[derive(Deserialize)]
pub(crate) struct ContextDto {
    pub uri: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PlayerDto {
    pub device: Option<DeviceDto>,
    pub item: Option<TrackDto>,
    pub context: Option<ContextDto>,
    pub progress_ms: Option<u64>,
    pub is_playing: Option<bool>,
    pub shuffle_state: Option<bool>,
    pub repeat_state: Option<RepeatDto>,
}

#[derive(Default, Deserialize)]
pub(crate) struct RefusalDto {
    pub error: Option<RefusalDetailDto>,
}

#[derive(Default, Deserialize)]
pub(crate) struct RefusalDetailDto {
    pub reason: Option<String>,
    pub message: Option<String>,
}
