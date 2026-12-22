use std::{cmp::Reverse, collections::HashSet, sync::Arc};

use sillon_domain::{Album, Artist, MatchQuality, Playlist, Track, match_quality, normalize};

use super::{
    Library,
    item::{Listed, MediaItem},
    sequencer::{Effects, Sequencer},
};
use crate::ports::{
    Catalog, JobRunner, LibraryKind, PortError, PortResult, SearchPage, SearchResults, StateStore,
};

/// Items of each kind taken from the local library.
const LOCAL_LIMIT: usize = 10;
const MAX_RECENT: usize = 12;
pub(crate) const RECENT_SEARCHES_KEY: &str = "search.recent";

/// Receives the results: those of the library at once, then again each time more arrive.
pub type SearchSink = Arc<dyn Fn(SearchView) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchStatus {
    /// Waiting for the service. What is already known can be shown.
    Loading,
    Ready {
        has_more: bool,
    },
    /// The service did not answer; [`Search::more`] tries again.
    Failed(PortError),
}

/// Everything found so far for `query`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchView {
    /// As typed.
    pub query: Arc<str>,
    /// The single most likely answer. It is also in `results`.
    pub best: Option<MediaItem>,
    /// Best match first, without duplicates.
    pub results: SearchResults,
    pub status: SearchStatus,
}

pub struct SearchPorts {
    pub catalog: Arc<dyn Catalog>,
    pub library: Arc<Library>,
    pub state: Arc<dyn StateStore>,
    pub jobs: Arc<dyn JobRunner>,
}

/// Searches the library and the catalog at the same time, one query at a time.
pub struct Search {
    ports: SearchPorts,
    current: Sequencer<Current>,
    /// Orders the changes made to the stored list of recent searches.
    recent: Sequencer<()>,
}

#[derive(Default)]
struct Current {
    searches: u64,
    session: Option<Session>,
}

/// What is known about the query on screen.
struct Session {
    id: u64,
    text: Arc<str>,
    normalized: String,
    local: SearchResults,
    pages: Vec<SearchResults>,
    status: SearchStatus,
    sink: SearchSink,
}

/// A page of results to ask for.
#[derive(Clone, PartialEq, Eq)]
struct Request {
    session: u64,
    text: Arc<str>,
    page: SearchPage,
}

impl Search {
    pub fn new(ports: SearchPorts) -> Arc<Self> {
        let current = Sequencer::new(Current::default());
        Arc::new(Self { ports, current, recent: Sequencer::new(()) })
    }

    /// Replaces the current search. Nothing more is delivered for the previous one.
    ///
    /// Text without any letter or digit ends the search and delivers nothing.
    pub fn search(self: &Arc<Self>, text: &str, sink: SearchSink) {
        let normalized = normalize(text);
        let text: Arc<str> = text.trim().into();
        if normalized.is_empty() {
            self.current.update(|current, _| current.session = None);
            return;
        }
        let already_known = self.current.update(|current, effects| {
            let session = current.session.as_mut();
            // Typing a space or an accent asks for nothing new.
            let same = session.filter(|session| {
                session.normalized == normalized
                    && !matches!(session.status, SearchStatus::Failed(_))
            });
            same.map(|session| {
                session.text = Arc::clone(&text);
                session.sink = Arc::clone(&sink);
                session.publish(effects);
            })
        });
        if already_known.is_some() {
            return;
        }
        let local = self.ports.library.search(&text, LOCAL_LIMIT);
        let local = local.inspect_err(|e| log::warn!("the library cannot be searched: {e}"));
        let request = self.current.update(|current, effects| {
            current.searches += 1;
            let session = current.session.insert(Session {
                id: current.searches,
                text,
                normalized,
                local: local.unwrap_or_default(),
                pages: Vec::new(),
                status: SearchStatus::Loading,
                sink,
            });
            session.publish(effects);
            session.request()
        });
        self.fetch(request);
    }

    /// Fetches the following page of results, or the one that failed. Does nothing while a page is
    /// on its way or when there is nothing more.
    pub fn more(self: &Arc<Self>) {
        let request = self.current.update(|current, effects| {
            let session = current.session.as_mut()?;
            match session.status {
                SearchStatus::Loading | SearchStatus::Ready { has_more: false } => None,
                SearchStatus::Ready { has_more: true } | SearchStatus::Failed(_) => {
                    session.status = SearchStatus::Loading;
                    session.publish(effects);
                    Some(session.request())
                }
            }
        });
        if let Some(request) = request {
            self.fetch(request);
        }
    }

    fn fetch(self: &Arc<Self>, request: Request) {
        let search = Arc::clone(self);
        self.ports.jobs.run(Box::new(move || {
            let is_current = |current: &Current| {
                current.session.as_ref().is_some_and(|session| session.id == request.session)
            };
            // The user may have typed something else since: do not bother the service.
            if search.current.read(is_current) {
                let answer = search.ports.catalog.search(&request.text, request.page);
                search.received(request.session, answer);
            }
        }));
    }

    fn received(&self, session: u64, answer: PortResult<SearchResults>) {
        self.current.update(|current, effects| {
            let known = current.session.as_mut();
            let Some(session) = known.filter(|known| known.id == session) else { return };
            match answer {
                Ok(results) => {
                    // A page may hold fewer items than it should; only an empty one is the last.
                    session.status = SearchStatus::Ready { has_more: !results.is_empty() };
                    session.pages.push(results);
                }
                Err(error) => session.status = SearchStatus::Failed(error),
            }
            session.publish(effects);
        });
    }
}

// --- Recent searches ---------------------------------------------------------------------------

impl Search {
    /// Latest first.
    pub fn recent(&self) -> Vec<String> {
        recent_searches(self.ports.state.as_ref())
    }

    /// To call when a search was useful, not at every keystroke.
    pub fn remember(&self, text: &str) {
        let (text, normalized) = (text.trim().to_owned(), normalize(text));
        if normalized.is_empty() {
            return;
        }
        self.edit_recent(move |recent| {
            recent.retain(|other| normalize(other) != normalized);
            recent.insert(0, text);
            recent.truncate(MAX_RECENT);
        });
    }

    pub fn forget(&self, text: &str) {
        let normalized = normalize(text);
        self.edit_recent(move |recent| recent.retain(|other| normalize(other) != normalized));
    }

    pub fn forget_all(&self) {
        self.edit_recent(Vec::clear);
    }

    fn edit_recent(&self, edit: impl FnOnce(&mut Vec<String>) + Send + 'static) {
        let state = Arc::clone(&self.ports.state);
        self.recent.update(|(), effects| {
            effects.push(move || {
                let mut recent = recent_searches(state.as_ref());
                edit(&mut recent);
                let saved = serde_json::to_string(&recent)
                    .map_err(|error| PortError::Storage(error.to_string()))
                    .and_then(|text| state.save(RECENT_SEARCHES_KEY, &text));
                if let Err(error) = saved {
                    log::warn!("recent searches cannot be saved: {error}");
                }
            });
        });
    }
}

fn recent_searches(state: &dyn StateStore) -> Vec<String> {
    let text = state.load(RECENT_SEARCHES_KEY).ok().flatten();
    text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

// --- Ranking -----------------------------------------------------------------------------------

/// What a query is compared with.
trait Named: Listed {
    fn name(&self) -> &str;
    /// Who made it, when people also search for that.
    fn credits(&self) -> Option<String> {
        None
    }
}

impl Named for Track {
    fn name(&self) -> &str {
        &self.title
    }

    fn credits(&self) -> Option<String> {
        Some(self.artist_line())
    }
}

impl Named for Album {
    fn name(&self) -> &str {
        &self.title
    }

    fn credits(&self) -> Option<String> {
        Some(self.artist_line())
    }
}

impl Named for Artist {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Playlist {
    fn name(&self) -> &str {
        &self.name
    }
}

/// `query` is normalized.
fn quality(query: &str, item: &impl Named) -> Option<MatchQuality> {
    let name = normalize(item.name());
    match_quality(query, &name).or_else(|| {
        let everything = format!("{name} {}", normalize(&item.credits()?));
        match_quality(query, &everything).map(|_| MatchQuality::Words)
    })
}

struct Candidate<T> {
    item: T,
    quality: Option<MatchQuality>,
    in_library: bool,
    /// Rank given by the library or by the service, which knows what is popular.
    place: usize,
}

/// Merges what the library and the service found: best match first, then what the user already
/// has, then the order of the source. Later pages follow in the order they came, so that a list
/// being scrolled never moves.
fn merge<T: Named>(query: &str, local: &[T], pages: &[&[T]]) -> Vec<Candidate<T>> {
    let mut seen = HashSet::new();
    let mut candidate = |place: usize, item: &T, in_library: bool| {
        let (item, quality) = (item.clone(), quality(query, item));
        seen.insert(item.uri()).then_some(Candidate { item, quality, in_library, place })
    };
    let mut all: Vec<_> =
        local.iter().enumerate().filter_map(|(at, item)| candidate(at, item, true)).collect();
    let mut pages = pages.iter();
    if let Some(first) = pages.next() {
        all.extend(first.iter().enumerate().filter_map(|(at, item)| candidate(at, item, false)));
    }
    all.sort_by_key(|found| (Reverse(found.quality), !found.in_library, found.place));
    for item in pages.flat_map(|page| page.iter()) {
        all.extend(candidate(all.len(), item, false));
    }
    all
}

/// Compares the first answer of each kind.
fn best(firsts: Vec<Option<Candidate<MediaItem>>>) -> Option<MediaItem> {
    let rank = |found: &Candidate<MediaItem>| {
        let kind = match found.item.kind() {
            // Nothing is named like the query: it may well be words from a song.
            LibraryKind::LikedTracks if found.quality.is_none() => 4,
            LibraryKind::Artists => 3,
            LibraryKind::LikedTracks => 2,
            LibraryKind::Albums => 1,
            LibraryKind::Playlists => 0,
        };
        (found.quality, found.in_library, Reverse(found.place), kind)
    };
    firsts.into_iter().flatten().max_by_key(rank).map(|found| found.item)
}

impl Session {
    fn request(&self) -> Request {
        Request {
            session: self.id,
            text: Arc::clone(&self.text),
            page: SearchPage(self.pages.len() as u16),
        }
    }

    fn publish(&self, effects: &mut Effects) {
        let (view, sink) = (self.view(), Arc::clone(&self.sink));
        effects.push(move || sink(view));
    }

    fn view(&self) -> SearchView {
        fn first<T: Named>(found: &[Candidate<T>]) -> Option<Candidate<MediaItem>> {
            let &Candidate { ref item, quality, in_library, place } = found.first()?;
            Some(Candidate { item: item.clone().into(), quality, in_library, place })
        }
        fn items<T>(found: Vec<Candidate<T>>) -> Vec<T> {
            found.into_iter().map(|found| found.item).collect()
        }
        let (query, local) = (&self.normalized, &self.local);
        let pages = &self.pages;
        let tracks =
            merge(query, &local.tracks, &pages.iter().map(|p| &*p.tracks).collect::<Vec<_>>());
        let artists =
            merge(query, &local.artists, &pages.iter().map(|p| &*p.artists).collect::<Vec<_>>());
        let albums =
            merge(query, &local.albums, &pages.iter().map(|p| &*p.albums).collect::<Vec<_>>());
        let playlists = merge(
            query,
            &local.playlists,
            &pages.iter().map(|p| &*p.playlists).collect::<Vec<_>>(),
        );
        SearchView {
            query: Arc::clone(&self.text),
            best: best(vec![first(&artists), first(&tracks), first(&albums), first(&playlists)]),
            results: SearchResults {
                tracks: items(tracks),
                artists: items(artists),
                albums: items(albums),
                playlists: items(playlists),
            },
            status: self.status.clone(),
        }
    }
}
