//! Answers of the service, turned into domain values. Pure: bytes in, values out.
//!
//! Public for the benchmarks only: the adapters are the intended way in.

use std::{sync::Arc, time::Duration};

use serde::Deserialize;
use sillon_application::ports::{Cursor, Page, PortError, PortResult, RemoteState, SearchResults};
use sillon_domain::{
    Album, AlbumKind, AlbumRef, Artist, ArtistRef, Artwork, ArtworkVariant, Device, DeviceKind,
    MediaUri, PlayContext, Playlist, RepeatMode, Track, UserProfile, UserRef,
};

use crate::dto::{
    AlbumDto, AlbumType, ArtistDto, DeviceDto, DevicesDto, EntryDto, FollowingDto, Images,
    ItemKind, ListingDto, PlayerDto, PlaylistDto, QueueDto, RefusalDetailDto, RefusalDto,
    RepeatDto, SavedAlbumDto, SearchDto, TrackDto, UserDto,
};

/// One page of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing<T> {
    /// `None` for what Sillon cannot use (podcasts, local files, removed items): they still count
    /// in positions and offsets.
    pub entries: Vec<Option<T>>,
    /// The service announces another page.
    pub more: bool,
    /// Size of the whole listing, unusable entries included.
    pub total: Option<u32>,
}

impl<T> Listing<T> {
    pub(crate) fn into_items(self) -> Vec<T> {
        self.entries.into_iter().flatten().collect()
    }

    /// Where the next page starts, given where this one does.
    pub(crate) fn next_offset(&self, offset: usize) -> Option<usize> {
        // An empty page that announces another would never move forward.
        (self.more && !self.entries.is_empty()).then(|| offset + self.entries.len())
    }
}

fn json<'a, T: Deserialize<'a>>(body: &'a [u8]) -> PortResult<T> {
    serde_json::from_slice(body).map_err(|error| PortError::Protocol(format!("JSON: {error}")))
}

/// A page whose items are read as `D` and converted; the content is mandatory.
fn listing<'a, D: Deserialize<'a>, T>(
    body: &'a [u8],
    convert: impl Fn(D) -> Option<T>,
) -> PortResult<Listing<T>> {
    json::<ListingDto<D>>(body)?
        .map(convert)
        .ok_or_else(|| PortError::Protocol("listing without content".into()))
}

fn incomplete(what: &str) -> PortError {
    PortError::Protocol(format!("{what} without an identifier or a name"))
}

// --- Catalog -------------------------------------------------------------------------------

/// The answer of `/search`.
pub fn search(body: &[u8]) -> PortResult<SearchResults> {
    let dto: SearchDto = json(body)?;
    Ok(SearchResults {
        tracks: usable(dto.tracks, TrackDto::into_track),
        artists: usable(dto.artists, ArtistDto::into_artist),
        albums: usable(dto.albums, AlbumDto::into_album),
        playlists: usable(dto.playlists, |dto| Some(dto.into_parts()?.0)),
    })
}

pub(crate) fn track(body: &[u8]) -> PortResult<Track> {
    json::<TrackDto>(body)?.into_track().ok_or_else(|| incomplete("track"))
}

/// An album and the first page of its tracks, when the answer has it.
pub(crate) fn album(body: &[u8]) -> PortResult<(Album, Option<Listing<Track>>)> {
    let mut dto: AlbumDto = json(body)?;
    let tracks = dto.tracks.take();
    let album = dto.into_album().ok_or_else(|| incomplete("album"))?;
    let reference = album.reference();
    let tracks = tracks.and_then(|page| page.map(|track| track.into_track_of(&reference)));
    Ok((album, tracks))
}

/// A page of `/albums/{id}/tracks`, whose tracks do not say which album they are on.
pub(crate) fn album_tracks(body: &[u8], album: &AlbumRef) -> PortResult<Listing<Track>> {
    listing(body, |track: TrackDto| track.into_track_of(album))
}

pub(crate) fn artist(body: &[u8]) -> PortResult<Artist> {
    json::<ArtistDto>(body)?.into_artist().ok_or_else(|| incomplete("artist"))
}

pub(crate) struct Release {
    pub album: Album,
    /// `2020`, `2020-05` or `2020-05-01`: sorts as text.
    pub date: String,
}

pub(crate) fn releases(body: &[u8]) -> PortResult<Listing<Release>> {
    listing(body, |dto: AlbumDto| {
        let date = dto.release_date.clone().unwrap_or_default();
        Some(Release { album: dto.into_album()?, date })
    })
}

// --- Playlists -----------------------------------------------------------------------------

/// A playlist and the first page of its content, unless the service hides it.
pub(crate) fn playlist(body: &[u8]) -> PortResult<(Playlist, Option<Listing<Track>>)> {
    json::<PlaylistDto>(body)?.into_parts().ok_or_else(|| incomplete("playlist"))
}

/// A page of tracks with something about each: playlist content, liked tracks, history.
pub fn entries(body: &[u8]) -> PortResult<Listing<Track>> {
    listing(body, EntryDto::into_track)
}

// --- Library -------------------------------------------------------------------------------

pub(crate) fn profile(body: &[u8]) -> PortResult<UserProfile> {
    let mut dto: UserDto = json(body)?;
    let artwork = artwork(dto.images.take());
    let UserRef { id, name } = dto.into_reference().ok_or_else(|| incomplete("profile"))?;
    Ok(UserProfile { id, name, artwork })
}

pub(crate) fn saved_albums(body: &[u8]) -> PortResult<Listing<Album>> {
    listing(body, |entry: SavedAlbumDto| entry.album?.into_album())
}

pub(crate) fn playlists(body: &[u8]) -> PortResult<Listing<Playlist>> {
    listing(body, |dto: PlaylistDto| Some(dto.into_parts()?.0))
}

pub(crate) fn tracks(body: &[u8]) -> PortResult<Listing<Track>> {
    listing(body, TrackDto::into_track)
}

pub(crate) fn artists(body: &[u8]) -> PortResult<Listing<Artist>> {
    listing(body, ArtistDto::into_artist)
}

/// The only listing that goes on after an artist rather than from a position.
pub(crate) fn followed_artists(body: &[u8]) -> PortResult<Page<Artist>> {
    let mut dto = json::<FollowingDto>(body)?.artists;
    let after = dto.cursors.take().and_then(|cursors| cursors.after);
    let total = dto.total;
    let items = usable(Some(dto), ArtistDto::into_artist);
    Ok(Page { next: after.filter(|_| !items.is_empty()).map(Cursor), items, total })
}

/// Yes or no for each of `count` things.
pub(crate) fn flags(body: &[u8], count: usize) -> PortResult<Vec<bool>> {
    let flags: Vec<bool> = json(body)?;
    if flags.len() == count {
        Ok(flags)
    } else {
        Err(PortError::Protocol(format!("{} answers for {count} questions", flags.len())))
    }
}

// --- Player --------------------------------------------------------------------------------

/// `None` when nothing is active: no body, or no device.
pub(crate) fn player_state(body: &[u8]) -> PortResult<Option<RemoteState>> {
    if body.is_empty() {
        return Ok(None);
    }
    let dto: PlayerDto = json(body)?;
    let Some(device) = dto.device else { return Ok(None) };
    Ok(Some(RemoteState {
        device: device.into_device(),
        track: dto.item.and_then(TrackDto::into_track),
        context: dto.context.and_then(|context| play_context(&context.uri?)),
        position: Duration::from_millis(dto.progress_ms.unwrap_or(0)),
        playing: dto.is_playing.unwrap_or(false),
        shuffle: dto.shuffle_state.unwrap_or(false),
        repeat: match dto.repeat_state {
            Some(RepeatDto::Context) => RepeatMode::All,
            Some(RepeatDto::Track) => RepeatMode::One,
            Some(RepeatDto::Off) | None => RepeatMode::Off,
        },
    }))
}

/// The devices that accept commands.
pub(crate) fn devices(body: &[u8]) -> PortResult<Vec<Device>> {
    let devices = json::<DevicesDto>(body)?.devices.unwrap_or_default().into_iter().flatten();
    let controllable =
        devices.filter(|device| device.id.is_some() && device.is_restricted != Some(true));
    Ok(controllable.map(DeviceDto::into_device).collect())
}

/// What plays next, podcasts left out. Nothing when nothing is active.
pub(crate) fn queue(body: &[u8]) -> PortResult<Vec<Track>> {
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let queue = json::<QueueDto>(body)?.queue.unwrap_or_default().into_iter().flatten();
    Ok(queue.filter_map(TrackDto::into_track).collect())
}

fn play_context(uri: &str) -> Option<PlayContext> {
    // Older forms name the user in between: `spotify:user:<name>:playlist:<id>`.
    let of_user = uri.strip_prefix("spotify:user:").and_then(|rest| rest.split_once(':'));
    match of_user {
        Some((_, "collection")) => Some(PlayContext::LikedTracks),
        Some((_, resource)) => play_context(&format!("spotify:{resource}")),
        None => match uri.parse().ok()? {
            MediaUri::Album(id) => Some(PlayContext::Album(id)),
            MediaUri::Playlist(id) => Some(PlayContext::Playlist(id)),
            MediaUri::Artist(id) => Some(PlayContext::Artist(id)),
            MediaUri::Track(_) => None,
        },
    }
}

// --- Refusals ------------------------------------------------------------------------------

/// Why the service said no. Empty when it does not explain itself.
pub(crate) fn refusal(body: &[u8]) -> RefusalDetailDto {
    json::<RefusalDto>(body).ok().and_then(|dto| dto.error).unwrap_or_default()
}

impl RefusalDetailDto {
    /// Only the player gives a reason; everywhere else the message is the only hint.
    pub fn needs_premium(&self) -> bool {
        self.reason.as_deref() == Some("PREMIUM_REQUIRED")
            || self.message.as_ref().is_some_and(|text| text.to_lowercase().contains("premium"))
    }
}

// --- Mapping -------------------------------------------------------------------------------

impl<D> ListingDto<D> {
    /// `None` when the listing has a size but no content.
    fn map<T>(self, convert: impl Fn(D) -> Option<T>) -> Option<Listing<T>> {
        Some(Listing {
            entries: self.items?.into_iter().map(|item| item.and_then(&convert)).collect(),
            more: self.next.is_some(),
            total: self.total,
        })
    }
}

fn usable<D, T>(listing: Option<ListingDto<D>>, convert: impl Fn(D) -> Option<T>) -> Vec<T> {
    let items = listing.and_then(|listing| listing.items).unwrap_or_default();
    items.into_iter().flatten().filter_map(convert).collect()
}

fn artwork(images: Images) -> Artwork {
    let variant = |url, width| ArtworkVariant { url, width };
    let images = images.unwrap_or_default().into_iter();
    Artwork::new(images.filter_map(|image| Some(variant(image.url?, image.width))))
}

fn artist_refs(artists: Option<Vec<ArtistDto>>) -> Vec<ArtistRef> {
    let artists = artists.unwrap_or_default().into_iter();
    artists.filter_map(|artist| Some(ArtistRef { id: artist.id?, name: artist.name? })).collect()
}

/// The first four characters of a date, unless they are the `0000` of an unknown one.
fn year(date: &str) -> Option<u16> {
    date.get(..4)?.parse().ok().filter(|year| *year > 0)
}

impl EntryDto {
    fn into_track(self) -> Option<Track> {
        self.item.or(self.track)?.into_track()
    }
}

impl TrackDto {
    /// `None` for podcast episodes and for local files, which have no identifier.
    fn into_track(mut self) -> Option<Track> {
        let album = self.album.take().and_then(AlbumDto::into_reference).unwrap_or_else(|| {
            AlbumRef { id: "".into(), title: "".into(), artwork: Artwork::default() }
        });
        self.with_album(album)
    }

    fn into_track_of(self, album: &AlbumRef) -> Option<Track> {
        self.with_album(album.clone())
    }

    fn with_album(self, album: AlbumRef) -> Option<Track> {
        if self.kind == Some(ItemKind::Unsupported) {
            return None;
        }
        Some(Track {
            id: self.id?,
            title: self.name?,
            artists: artist_refs(self.artists),
            album,
            duration: Duration::from_millis(self.duration_ms.unwrap_or(0)),
            disc: self.disc_number.unwrap_or(1),
            number: self.track_number.unwrap_or(1),
            explicit: self.explicit.unwrap_or(false),
            playable: self.is_playable.unwrap_or(true) && self.restrictions.is_none(),
        })
    }
}

impl AlbumDto {
    fn into_reference(self) -> Option<AlbumRef> {
        Some(AlbumRef { id: self.id?, title: self.name?, artwork: artwork(self.images) })
    }

    fn into_album(self) -> Option<Album> {
        Some(Album {
            id: self.id?,
            title: self.name?,
            artists: artist_refs(self.artists),
            artwork: artwork(self.images),
            kind: match self.album_type {
                Some(AlbumType::Single) => AlbumKind::Single,
                Some(AlbumType::Compilation) => AlbumKind::Compilation,
                Some(AlbumType::Album) | None => AlbumKind::Album,
            },
            release_year: self.release_date.as_deref().and_then(year),
            total_tracks: self.total_tracks.unwrap_or(0),
        })
    }
}

impl ArtistDto {
    fn into_artist(self) -> Option<Artist> {
        Some(Artist { id: self.id?, name: self.name?, artwork: artwork(self.images) })
    }
}

impl UserDto {
    fn into_reference(self) -> Option<UserRef> {
        let id = self.id?;
        // Accounts without a display name are shown by their identifier, as the service does.
        let name = self.display_name.unwrap_or_else(|| id.as_str().into());
        Some(UserRef { id, name })
    }
}

impl DeviceDto {
    /// A device without an identifier can be shown as playing but not chosen.
    fn into_device(self) -> Device {
        Device {
            id: self.id.unwrap_or_else(|| "".into()),
            name: self.name.unwrap_or_else(|| "".into()),
            kind: self.kind.as_deref().map_or(DeviceKind::Other, device_kind),
            active: self.is_active.unwrap_or(false),
            volume: self.volume_percent.map(|percent| percent.min(100) as u8),
        }
    }
}

fn device_kind(name: &str) -> DeviceKind {
    // The case varies from one device to another: `TV` or `Tv`.
    match name.to_ascii_lowercase().as_str() {
        "smartphone" | "tablet" => DeviceKind::Phone,
        "computer" => DeviceKind::Computer,
        "speaker" | "avr" | "audiodongle" | "castaudio" => DeviceKind::Speaker,
        "tv" | "stb" | "castvideo" | "gameconsole" => DeviceKind::Tv,
        "automobile" => DeviceKind::Car,
        _ => DeviceKind::Other,
    }
}

impl PlaylistDto {
    /// The playlist itself, and its content when the answer has it.
    fn into_parts(self) -> Option<(Playlist, Option<Listing<Track>>)> {
        let content = self.items.or(self.tracks);
        let playlist = Playlist {
            total_tracks: content.as_ref().and_then(|content| content.total).unwrap_or(0),
            id: self.id?,
            name: self.name?,
            description: plain_text(&self.description.unwrap_or_default()),
            owner: self
                .owner
                .and_then(UserDto::into_reference)
                .unwrap_or_else(|| UserRef { id: "".into(), name: "".into() }),
            artwork: artwork(self.images),
            collaborative: self.collaborative.unwrap_or(false),
            snapshot: self.snapshot_id.unwrap_or_else(|| "".into()),
        };
        Some((playlist, content.and_then(|content| content.map(EntryDto::into_track))))
    }
}

/// The service writes descriptions in HTML: decodes the entities and drops the tags.
fn plain_text(html: &str) -> Arc<str> {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(['&', '<']) {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some((c, after)) = entity(rest) {
            text.push(c);
            rest = after;
        } else if let Some(after) = tag(rest) {
            rest = after;
        } else {
            text.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    text.push_str(rest);
    text.into()
}

/// The character of the entity `text` starts with, and what follows it.
fn entity(text: &str) -> Option<(char, &str)> {
    let (name, after) = text.strip_prefix('&')?.split_once(';')?;
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(digits) => u32::from_str_radix(digits, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    };
    Some((c, after))
}

/// What follows the tag `text` starts with.
fn tag(text: &str) -> Option<&str> {
    let (name, after) = text.strip_prefix('<')?.split_once('>')?;
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/').then_some(after)
}
