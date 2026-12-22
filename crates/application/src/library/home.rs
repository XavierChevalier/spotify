use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use sillon_domain::{Album, AlbumRef, Artist, ArtistId, ArtistRef, MediaUri, Playlist, Track};

use super::{
    Library, Pages,
    item::MediaItem,
    pages::{Delivery, Ending, Fetched, Shelf},
    sequencer::Sequencer,
};
use crate::ports::{Clock, History, JobRunner, PortError, PortResult, StateStore, TimeRange};

const HOME_KEY: &str = "home";
pub(crate) const RESUME_KEY: &str = "home.resume";

const RESUME_ITEMS: usize = 8;
const SECTION_ITEMS: usize = 20;
const REDISCOVER_ITEMS: usize = 10;
/// Below these numbers, recent tracks are a coincidence rather than a listening session.
const TRACKS_OF_AN_ALBUM: usize = 2;
const TRACKS_OF_AN_ARTIST: usize = 3;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HomeSectionKind {
    /// Albums, playlists and artists to pick up where the user left off.
    Resume,
    RecentlyPlayed,
    OnRepeat,
    YourArtists,
    /// Saved albums drawn at random, the same ones all day.
    Rediscover,
}

/// What a card of the home page shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeItem {
    Track(Track),
    Album { album: AlbumRef, artists: Vec<ArtistRef> },
    Artist(Artist),
    Playlist(Playlist),
}

impl HomeItem {
    pub fn uri(&self) -> MediaUri {
        match self {
            Self::Track(track) => track.uri(),
            Self::Album { album, .. } => MediaUri::Album(album.id.clone()),
            Self::Artist(artist) => artist.uri(),
            Self::Playlist(playlist) => playlist.uri(),
        }
    }
}

impl From<MediaItem> for HomeItem {
    fn from(item: MediaItem) -> Self {
        match item {
            MediaItem::Track(track) => Self::Track(track),
            MediaItem::Album(album) => {
                Self::Album { album: album.reference(), artists: album.artists }
            }
            MediaItem::Artist(artist) => Self::Artist(artist),
            MediaItem::Playlist(playlist) => Self::Playlist(playlist),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSection {
    pub kind: HomeSectionKind,
    /// Never empty.
    pub items: Vec<HomeItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomePage {
    pub sections: Vec<HomeSection>,
}

pub struct HomePorts {
    pub history: Arc<dyn History>,
    pub library: Arc<Library>,
    pub pages: Arc<Pages>,
    pub state: Arc<dyn StateStore>,
    pub clock: Arc<dyn Clock>,
    pub jobs: Arc<dyn JobRunner>,
}

/// The first page of the app.
pub struct Home {
    ports: HomePorts,
    shelf: Arc<Shelf<HomePage>>,
    /// Orders the changes made to the stored list of what was played.
    played: Sequencer<()>,
}

impl Home {
    pub fn new(ports: HomePorts) -> Arc<Self> {
        let shelf = Shelf::new(&ports.pages, &ports.jobs);
        Arc::new(Self { ports, shelf, played: Sequencer::new(()) })
    }

    /// Delivers the last known home at once, then the current one if it differs.
    ///
    /// A section that cannot be built is left out; when the reason is temporary (no network), its
    /// last known version stays. The page only fails when there is nothing at all to show.
    pub fn load(self: &Arc<Self>, deliver: Delivery<HomePage>) {
        self.show(deliver, None);
    }

    /// The same for the user who asks for it: `ending` tells them what could not be reached.
    pub fn refresh(self: &Arc<Self>, deliver: Delivery<HomePage>, ending: Ending) {
        self.show(deliver, Some(ending));
    }

    fn show(self: &Arc<Self>, deliver: Delivery<HomePage>, ending: Option<Ending>) {
        let home = Arc::clone(self);
        let key = HOME_KEY.to_owned();
        self.shelf.show(key, deliver, ending, |_, _| false, move || home.build());
    }

    /// Remembers that the user started an album, a playlist or an artist from Sillon. The history
    /// of the service only holds tracks: without this, playlists could not be resumed.
    pub fn played(&self, item: impl Into<MediaItem>) {
        let item = item.into();
        if matches!(item, MediaItem::Track(_)) {
            return;
        }
        let state = Arc::clone(&self.ports.state);
        self.played.update(|(), effects| {
            effects.push(move || {
                let uri = item.uri();
                let mut resumable = resumable(state.as_ref());
                resumable.retain(|other| other.uri() != uri);
                resumable.insert(0, item);
                resumable.truncate(RESUME_ITEMS);
                let saved = serde_json::to_string(&resumable)
                    .map_err(|error| PortError::Storage(error.to_string()))
                    .and_then(|text| state.save(RESUME_KEY, &text));
                if let Err(error) = saved {
                    log::warn!("what was played cannot be saved: {error}");
                }
            });
        });
    }

    fn build(&self) -> PortResult<Fetched<HomePage>> {
        let last_known = self.ports.pages.read::<HomePage>(HOME_KEY);
        let last_known = last_known.map(|(page, _)| page).unwrap_or_default();
        let history = &self.ports.history;
        let recent = history.recently_played();
        let top_tracks = history.top_tracks(TimeRange::Short);
        let artists = history.top_artists(TimeRange::Medium);
        let followed = self.ports.library.artists();

        let known_artists: HashMap<_, _> = [&artists, &followed]
            .into_iter()
            .flat_map(|artists| artists.as_deref().unwrap_or_default())
            .map(|artist| (&artist.id, artist))
            .collect();
        let last_section = |kind| last_known.sections.iter().find(|section| section.kind == kind);
        let sessions = match &recent {
            Ok(recent) => sessions(recent, &known_artists),
            Err(error) => last_section(HomeSectionKind::Resume)
                .filter(|_| error.is_transient())
                .map(|section| section.items.clone())
                .unwrap_or_default(),
        };
        let played = resumable(self.ports.state.as_ref()).into_iter().map(HomeItem::from);
        let resume = take_distinct(played.chain(sessions), RESUME_ITEMS);
        let track_items = |tracks: &[Track]| {
            take_distinct(tracks.iter().cloned().map(HomeItem::Track), SECTION_ITEMS)
        };
        let artist_items = |artists: &[Artist]| {
            take_distinct(artists.iter().cloned().map(HomeItem::Artist), SECTION_ITEMS)
        };
        let your_artists = match (&artists, &followed) {
            (Ok(top), _) if !top.is_empty() => Ok(artist_items(top)),
            (_, Ok(followed)) if !followed.is_empty() => Ok(artist_items(followed)),
            (top, _) => top.as_deref().map(artist_items),
        };
        let albums = self.ports.library.albums();
        let day = self.ports.clock.unix_ms() / DAY_MS;

        let mut failure: Option<PortError> = None;
        let sections = [
            (HomeSectionKind::Resume, Ok(resume)),
            (HomeSectionKind::RecentlyPlayed, recent.as_deref().map(track_items)),
            (HomeSectionKind::OnRepeat, top_tracks.as_deref().map(track_items)),
            (HomeSectionKind::YourArtists, your_artists),
            (HomeSectionKind::Rediscover, albums.as_ref().map(|albums| pick_albums(albums, day))),
        ];
        let sections = sections.into_iter().filter_map(|(kind, items)| {
            let items = items.unwrap_or_else(|error| {
                // One that may pass is worth telling before one that will not.
                if !failure.as_ref().is_some_and(PortError::is_transient) {
                    failure = Some(error.clone());
                }
                let known = last_section(kind).filter(|_| error.is_transient());
                known.map(|section| section.items.clone()).unwrap_or_default()
            });
            (!items.is_empty()).then_some(HomeSection { kind, items })
        });
        let page = HomePage { sections: sections.collect() };
        match failure {
            Some(error) if page.sections.is_empty() => Err(error),
            // The sections that failed for a moment are those of the last known page.
            failure => {
                let setback = failure.filter(PortError::is_transient);
                Ok(Fetched { page, complete: true, setback })
            }
        }
    }
}

fn resumable(state: &dyn StateStore) -> Vec<MediaItem> {
    let text = state.load(RESUME_KEY).ok().flatten();
    text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn take_distinct(items: impl Iterator<Item = HomeItem>, limit: usize) -> Vec<HomeItem> {
    let mut seen = HashSet::new();
    items.filter(|item| seen.insert(item.uri())).take(limit).collect()
}

/// Albums and artists the user was listening to, judging from the tracks played recently.
fn sessions(recent: &[Track], artists: &HashMap<&ArtistId, &Artist>) -> Vec<HomeItem> {
    let distinct = |same: &dyn Fn(&Track) -> bool| {
        recent.iter().filter(|track| same(track)).map(|track| &track.id).collect::<HashSet<_>>()
    };
    let mut found = Vec::new();
    for track in recent {
        let album = &track.album;
        if distinct(&|other| other.album.id == album.id).len() >= TRACKS_OF_AN_ALBUM {
            found.push(HomeItem::Album { album: album.clone(), artists: track.artists.clone() });
        } else if let Some(artist) = track.artists.first()
            && let Some(artist) = artists.get(&artist.id)
            && distinct(&|other| other.artists.first().is_some_and(|main| main.id == artist.id))
                .len()
                >= TRACKS_OF_AN_ARTIST
        {
            found.push(HomeItem::Artist((*artist).clone()));
        }
    }
    found
}

/// The same albums all day, others tomorrow. Saving or removing an album barely changes the
/// selection, because each one is drawn on its own.
fn pick_albums(albums: &[Album], day: u64) -> Vec<HomeItem> {
    let draw = |album: &Album| {
        let mut hasher = DefaultHasher::new();
        (day, album.id.as_str()).hash(&mut hasher);
        hasher.finish()
    };
    let mut drawn: Vec<_> = albums.iter().collect();
    drawn.sort_by_cached_key(|album| draw(album));
    drawn.into_iter().take(REDISCOVER_ITEMS).cloned().map(|it| MediaItem::from(it).into()).collect()
}
