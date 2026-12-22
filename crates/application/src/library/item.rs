use serde::{Deserialize, Serialize};
use sillon_domain::{Album, Artist, MediaUri, Playlist, Track};

use crate::ports::{Cursor, LibraryCache, LibraryKind, Page, PortResult, RemoteLibrary};

/// Anything the user can keep in their library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaItem {
    Track(Track),
    Album(Album),
    Artist(Artist),
    Playlist(Playlist),
}

impl MediaItem {
    pub fn uri(&self) -> MediaUri {
        match self {
            Self::Track(track) => track.uri(),
            Self::Album(album) => album.uri(),
            Self::Artist(artist) => artist.uri(),
            Self::Playlist(playlist) => playlist.uri(),
        }
    }

    /// The listing it belongs to.
    pub const fn kind(&self) -> LibraryKind {
        match self {
            Self::Track(_) => LibraryKind::LikedTracks,
            Self::Album(_) => LibraryKind::Albums,
            Self::Artist(_) => LibraryKind::Artists,
            Self::Playlist(_) => LibraryKind::Playlists,
        }
    }

    /// Where it stands in the local copy.
    pub(super) fn place(&self, cache: &dyn LibraryCache) -> PortResult<Option<usize>> {
        fn find<T: Listed>(cache: &dyn LibraryCache, uri: &MediaUri) -> PortResult<Option<usize>> {
            Ok(T::read(cache)?.iter().position(|item| item.uri() == *uri))
        }
        let uri = self.uri();
        match self {
            Self::Track(_) => find::<Track>(cache, &uri),
            Self::Album(_) => find::<Album>(cache, &uri),
            Self::Artist(_) => find::<Artist>(cache, &uri),
            Self::Playlist(_) => find::<Playlist>(cache, &uri),
        }
    }

    /// Puts it at the top of the local copy, or back where it stood.
    pub(super) fn insert(&self, cache: &dyn LibraryCache, place: Option<usize>) -> PortResult<()> {
        fn at<T: Listed>(cache: &dyn LibraryCache, item: &T, place: usize) -> PortResult<()> {
            let mut items = T::read(cache)?;
            items.retain(|other| other.uri() != item.uri());
            items.insert(place.min(items.len()), item.clone());
            T::replace(cache, &items)
        }
        match (self, place) {
            (Self::Track(track), None | Some(0)) => cache.put_track(track),
            (Self::Album(album), None | Some(0)) => cache.put_album(album),
            (Self::Artist(artist), None | Some(0)) => cache.put_artist(artist),
            (Self::Playlist(playlist), None | Some(0)) => cache.put_playlist(playlist),
            (Self::Track(track), Some(place)) => at(cache, track, place),
            (Self::Album(album), Some(place)) => at(cache, album, place),
            (Self::Artist(artist), Some(place)) => at(cache, artist, place),
            (Self::Playlist(playlist), Some(place)) => at(cache, playlist, place),
        }
    }
}

/// One kind of listing, seen the same way locally and remotely.
pub(super) trait Listed: Clone + PartialEq + Into<MediaItem> + Send + 'static {
    const KIND: LibraryKind;

    fn uri(&self) -> MediaUri;
    fn from_item(item: &MediaItem) -> Option<&Self>;
    fn read(cache: &dyn LibraryCache) -> PortResult<Vec<Self>>;
    fn replace(cache: &dyn LibraryCache, items: &[Self]) -> PortResult<()>;
    fn fetch(remote: &dyn RemoteLibrary, cursor: Option<&Cursor>) -> PortResult<Page<Self>>;
}

macro_rules! listed {
    ($($kind:ident: $type:ident, $read:ident, $replace:ident, $fetch:ident;)*) => {$(
        impl From<$type> for MediaItem {
            fn from(item: $type) -> Self {
                Self::$type(item)
            }
        }

        impl Listed for $type {
            const KIND: LibraryKind = LibraryKind::$kind;

            fn uri(&self) -> MediaUri {
                self.uri()
            }

            fn from_item(item: &MediaItem) -> Option<&Self> {
                match item {
                    MediaItem::$type(item) => Some(item),
                    _ => None,
                }
            }

            fn read(cache: &dyn LibraryCache) -> PortResult<Vec<Self>> {
                cache.$read()
            }

            fn replace(cache: &dyn LibraryCache, items: &[Self]) -> PortResult<()> {
                cache.$replace(items)
            }

            fn fetch(
                remote: &dyn RemoteLibrary,
                cursor: Option<&Cursor>,
            ) -> PortResult<Page<Self>> {
                remote.$fetch(cursor)
            }
        }
    )*};
}

listed! {
    LikedTracks: Track, liked_tracks, replace_liked_tracks, liked_tracks;
    Albums: Album, albums, replace_albums, saved_albums;
    Artists: Artist, artists, replace_artists, followed_artists;
    Playlists: Playlist, playlists, replace_playlists, playlists;
}
