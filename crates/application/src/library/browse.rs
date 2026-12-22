use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use sillon_domain::{Album, AlbumId, Artist, ArtistId, Lyrics, PlaylistId, Track, TrackId};

use super::{
    Library, Pages,
    pages::{Delivery, Ending, Fetched, Shelf},
};
use crate::ports::{
    AlbumDetail, ArtistInsights, Catalog, JobRunner, LyricsProvider, PlaylistDetail, PortError,
    PortResult, SearchPage,
};

const DAY: Duration = Duration::from_hours(24);
const ALBUM_LIMIT: Duration = Duration::from_hours(7 * 24);
const ARTIST_LIMIT: Duration = DAY;
/// For playlists outside the library, whose changes nothing announces.
const PLAYLIST_LIMIT: Duration = Duration::from_mins(5);
const LYRICS_LIMIT: Duration = Duration::from_hours(30 * 24);
/// Lyrics are often published some days after the track.
const NO_LYRICS_LIMIT: Duration = DAY;

/// Popular tracks worth looking for when the service does not list them.
const POPULAR_TRACKS: usize = 10;
/// Pages of search results read to find them.
const POPULAR_PAGES: u16 = 3;

/// Second way to read a playlist whose content the Web API hides.
pub trait HiddenPlaylists: Send + Sync {
    fn tracks(&self, id: &PlaylistId) -> PortResult<Vec<Track>>;
}

/// Everything the page of an artist shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistPage {
    pub artist: Artist,
    /// Newest first.
    pub albums: Vec<Album>,
    /// Most popular first. Empty when unknown.
    pub popular: Vec<Track>,
    /// Empty when unknown.
    pub related: Vec<Artist>,
}

#[derive(Clone)]
pub struct BrowsePorts {
    pub catalog: Arc<dyn Catalog>,
    pub insights: Arc<dyn ArtistInsights>,
    pub lyrics: Arc<dyn LyricsProvider>,
    pub hidden_playlists: Option<Arc<dyn HiddenPlaylists>>,
    pub library: Arc<Library>,
    pub pages: Arc<Pages>,
    pub jobs: Arc<dyn JobRunner>,
}

/// Opens the pages of the catalog: the kept version at once, the current one as soon as possible.
#[derive(Clone)]
pub struct Browse {
    ports: BrowsePorts,
    albums: Arc<Shelf<AlbumDetail>>,
    artists: Arc<Shelf<ArtistPage>>,
    playlists: Arc<Shelf<PlaylistDetail>>,
    lyrics: Arc<Shelf<Option<Arc<Lyrics>>>>,
    /// The user insists: fetches even what looks fresh, and tells how it ended.
    ending: Option<Ending>,
}

pub(super) fn playlist_key(id: &PlaylistId) -> String {
    format!("playlist:{id}")
}

fn complete<T>(page: T) -> Fetched<T> {
    Fetched { page, complete: true, setback: None }
}

impl Browse {
    pub fn new(ports: BrowsePorts) -> Arc<Self> {
        Arc::new(Self {
            albums: Shelf::new(&ports.pages, &ports.jobs),
            artists: Shelf::new(&ports.pages, &ports.jobs),
            playlists: Shelf::new(&ports.pages, &ports.jobs),
            lyrics: Shelf::new(&ports.pages, &ports.jobs),
            ending: None,
            ports,
        })
    }

    /// The same pages, always fetched: the user asks for the current version, and knows better than
    /// the age of the kept one. `ending` is told once for each page asked for.
    pub fn insisting(&self, ending: Ending) -> Arc<Self> {
        Arc::new(Self { ending: Some(ending), ..self.clone() })
    }

    pub fn album(&self, id: &AlbumId, deliver: Delivery<AlbumDetail>) {
        let (catalog, id) = (Arc::clone(&self.ports.catalog), id.clone());
        self.albums.show(
            format!("album:{id}"),
            deliver,
            self.ending.clone(),
            |_, age| age < ALBUM_LIMIT,
            move || catalog.album(&id).map(complete),
        );
    }

    pub fn artist(self: &Arc<Self>, id: &ArtistId, deliver: Delivery<ArtistPage>) {
        let (browse, id) = (Arc::clone(self), id.clone());
        self.artists.show(
            format!("artist:{id}"),
            deliver,
            self.ending.clone(),
            |_, age| age < ARTIST_LIMIT,
            move || browse.fetch_artist(&id),
        );
    }

    pub fn playlist(self: &Arc<Self>, id: &PlaylistId, deliver: Delivery<PlaylistDetail>) {
        let (browse, id) = (Arc::clone(self), id.clone());
        let listed = self.ports.library.listed_playlist(&id);
        self.playlists.show(
            playlist_key(&id),
            deliver,
            self.ending.clone(),
            move |page, age| match listed {
                Some(listed) => listed.snapshot == page.playlist.snapshot,
                None => age < PLAYLIST_LIMIT,
            },
            move || browse.fetch_playlist(&id),
        );
    }

    /// `Ok(None)` when the track has no lyrics.
    pub fn lyrics(&self, id: &TrackId, deliver: Delivery<Option<Arc<Lyrics>>>) {
        let (lyrics, id) = (Arc::clone(&self.ports.lyrics), id.clone());
        self.lyrics.show(
            format!("lyrics:{id}"),
            deliver,
            self.ending.clone(),
            |lyrics, age| age < if lyrics.is_some() { LYRICS_LIMIT } else { NO_LYRICS_LIMIT },
            move || lyrics.lyrics(&id).map(complete),
        );
    }

    fn fetch_artist(&self, id: &ArtistId) -> PortResult<Fetched<ArtistPage>> {
        let detail = self.ports.catalog.artist(id)?;
        let insights = &self.ports.insights;
        let popular = insights
            .popular_tracks(&detail.artist)
            .or_else(|_| self.search_popular_tracks(&detail.artist));
        let related = insights.related_artists(id);
        let failures = [popular.as_ref().err(), related.as_ref().err()];
        let setback = failures.into_iter().flatten().find(|error| error.is_transient()).cloned();
        Ok(Fetched {
            complete: setback.is_none(),
            setback,
            page: ArtistPage {
                artist: detail.artist,
                albums: detail.albums,
                popular: popular.unwrap_or_default(),
                related: related.unwrap_or_default(),
            },
        })
    }

    /// Search ranks by popularity, but also finds namesakes and tributes: only the tracks of this
    /// very artist are kept.
    fn search_popular_tracks(&self, artist: &Artist) -> PortResult<Vec<Track>> {
        let mut found: Vec<Track> = Vec::new();
        for page in 0..POPULAR_PAGES {
            let results = self.ports.catalog.search(&artist.name, SearchPage(page))?;
            if results.tracks.is_empty() {
                break;
            }
            for track in results.tracks {
                let by_artist = track.artists.iter().any(|other| other.id == artist.id);
                if by_artist && !found.iter().any(|known| known.id == track.id) {
                    found.push(track);
                }
            }
            if found.len() >= POPULAR_TRACKS {
                break;
            }
        }
        found.truncate(POPULAR_TRACKS);
        Ok(found)
    }

    fn fetch_playlist(&self, id: &PlaylistId) -> PortResult<Fetched<PlaylistDetail>> {
        let mut detail = self.ports.catalog.playlist(id)?;
        let mut setback = None;
        if detail.tracks.is_none()
            && let Some(hidden) = &self.ports.hidden_playlists
        {
            match hidden.tracks(id) {
                Ok(tracks) => detail.tracks = Some(tracks),
                Err(error) => setback = Some(error).filter(PortError::is_transient),
            }
        }
        // The listing then knows the same version, which is what tells that the page is fresh.
        if !self.ports.pages.is_held(&playlist_key(id)) {
            self.ports.library.playlist_changed(detail.playlist.clone());
        }
        Ok(Fetched { page: detail, complete: setback.is_none(), setback })
    }
}
