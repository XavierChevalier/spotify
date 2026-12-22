use std::{
    collections::{HashMap, HashSet},
    slice,
    sync::Arc,
    time::Duration,
};

use sillon_domain::{Album, Artist, MediaUri, Playlist, PlaylistId, Track};

use super::{
    item::{Listed, MediaItem},
    journal::Journal,
    sequencer::{Effects, Sequencer},
};
use crate::{
    AppEvent, EventSink, Notice,
    ports::{
        Clock, Cursor, JobRunner, LibraryCache, LibraryKind, PortError, PortResult, RemoteLibrary,
        SearchResults,
    },
};

/// Told once, when a synchronization ends.
type SyncDone = Box<dyn FnOnce(PortResult<()>) + Send>;

pub struct LibraryPorts {
    pub remote: Arc<dyn RemoteLibrary>,
    /// [`Library`] must be the only one to write to it.
    pub cache: Arc<dyn LibraryCache>,
    pub clock: Arc<dyn Clock>,
    pub jobs: Arc<dyn JobRunner>,
    pub events: EventSink,
}

/// The user's library: answers from the local copy, follows the service in the background.
pub struct Library {
    ports: LibraryPorts,
    state: Sequencer<State>,
}

#[derive(Default)]
struct State {
    /// Changes when the library is forgotten: work started before must not write any more.
    generation: u64,
    /// Items whose presence was changed here and is not settled with the service yet, oldest
    /// first.
    toggles: Vec<Toggle>,
    syncing: bool,
    /// Who waits for the end of the current synchronization.
    waiting: Vec<SyncDone>,
    /// What was downloaded before the connection dropped or the service asked to slow down.
    paused: Option<Downloads>,
    /// Monotonic time before which the service must be left alone.
    not_before: Duration,
    /// Present while a download is in progress or paused.
    journal: Option<Journal>,
    /// Entries the service counts but does not describe (gone from the catalog), as of the last
    /// complete download of each listing.
    missing: HashMap<LibraryKind, usize>,
}

/// The latest wish of the user about one item, and what is known of the service.
struct Toggle {
    uri: MediaUri,
    item: MediaItem,
    wanted: bool,
    /// Last state known to hold on the service; at first, assumed to be the local one.
    remote: bool,
    /// Where it stood in the listing before it was removed.
    place: Option<usize>,
}

impl State {
    fn toggle(&self, uri: &MediaUri) -> Option<&Toggle> {
        self.toggles.iter().find(|toggle| toggle.uri == *uri)
    }

    fn toggle_mut(&mut self, uri: &MediaUri) -> Option<&mut Toggle> {
        self.toggles.iter_mut().find(|toggle| toggle.uri == *uri)
    }
}

enum Step {
    First,
    At(Cursor),
    Done,
}

/// A listing being downloaded, page by page.
struct Download<T> {
    items: Vec<T>,
    seen: HashSet<MediaUri>,
    /// As announced by the first page. If the listing shrinks while it is read, an entry can be
    /// skipped: the next synchronization finds another total and reads it all again.
    total: Option<u32>,
    step: Step,
}

impl<T> Default for Download<T> {
    fn default() -> Self {
        let (items, seen) = (Vec::new(), HashSet::new());
        Self { items, seen, total: None, step: Step::First }
    }
}

#[derive(Default)]
struct Downloads {
    playlists: Download<Playlist>,
    albums: Download<Album>,
    artists: Download<Artist>,
    tracks: Download<Track>,
}

// --- Reading -----------------------------------------------------------------------------------

impl Library {
    pub fn new(ports: LibraryPorts) -> Arc<Self> {
        Arc::new(Self { ports, state: Sequencer::new(State::default()) })
    }

    pub fn liked_tracks(&self) -> PortResult<Vec<Track>> {
        self.ports.cache.liked_tracks()
    }

    pub fn albums(&self) -> PortResult<Vec<Album>> {
        self.ports.cache.albums()
    }

    pub fn artists(&self) -> PortResult<Vec<Artist>> {
        self.ports.cache.artists()
    }

    pub fn playlists(&self) -> PortResult<Vec<Playlist>> {
        self.ports.cache.playlists()
    }

    pub(super) fn search(&self, query: &str, limit: usize) -> PortResult<SearchResults> {
        self.ports.cache.search(query, limit)
    }

    /// Whether each item is in the library, the latest wishes of the user included.
    pub fn liked(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>> {
        let wanted: Vec<_> = self
            .state
            .read(|state| uris.iter().map(|uri| state.toggle(uri).map(|it| it.wanted)).collect());
        let stored = self.ports.cache.contains(uris)?;
        Ok(wanted
            .into_iter()
            .zip(stored)
            .map(|(wanted, stored)| wanted.unwrap_or(stored))
            .collect())
    }

    pub fn is_syncing(&self) -> bool {
        self.state.read(|state| state.syncing)
    }
}

// --- Changing ----------------------------------------------------------------------------------

impl Library {
    /// Likes a track, saves an album, follows an artist or a playlist. Shown at once, undone with
    /// a notice if the service refuses.
    pub fn add(self: &Arc<Self>, item: impl Into<MediaItem>) {
        self.set(item.into(), true);
    }

    /// Reverse of [`add`](Self::add). Deletes a playlist that belongs to the user.
    pub fn remove(self: &Arc<Self>, item: impl Into<MediaItem>) {
        self.set(item.into(), false);
    }

    fn set(self: &Arc<Self>, item: MediaItem, wanted: bool) {
        let uri = item.uri();
        let stored = self.ports.cache.contains(slice::from_ref(&uri));
        let present = stored.ok().and_then(|stored| stored.first().copied()).unwrap_or(!wanted);
        let start = self.state.update(|state, effects| {
            let known = state.toggle_mut(&uri);
            if known.as_ref().map_or(present, |toggle| toggle.wanted) == wanted {
                return None;
            }
            // A known toggle is being settled already.
            let start = known.is_none().then_some(state.generation);
            if let Some(toggle) = state.toggle_mut(&uri) {
                toggle.wanted = wanted;
            } else {
                let (uri, item) = (uri.clone(), item.clone());
                state.toggles.push(Toggle { uri, item, wanted, remote: present, place: None });
            }
            if let Some(journal) = &mut state.journal {
                if wanted { journal.put(item.clone()) } else { journal.drop(uri.clone()) }
            }
            if wanted {
                self.insert(effects, item, None);
            } else {
                self.take_out(effects, item);
            }
            start
        });
        if let Some(generation) = start {
            let library = Arc::clone(self);
            self.ports.jobs.run(Box::new(move || library.settle(generation, &uri)));
        }
    }

    /// Tells the service the latest wish about `uri`, again if it changed meanwhile.
    fn settle(self: &Arc<Self>, generation: u64, uri: &MediaUri) {
        let wish = || {
            self.state.read(|state| {
                let toggle = state.toggle(uri).filter(|_| state.generation == generation);
                toggle.map(|toggle| toggle.wanted)
            })
        };
        while let Some(target) = wish() {
            let uris = slice::from_ref(uri);
            let remote = &self.ports.remote;
            let result = if target { remote.add(uris) } else { remote.remove(uris) };
            self.state.update(|state, effects| {
                if state.generation != generation {
                    return;
                }
                let position = state.toggles.iter().position(|toggle| toggle.uri == *uri);
                let Some(position) = position else { return };
                let toggle = &mut state.toggles[position];
                if result.is_ok() {
                    toggle.remote = target;
                    toggle.place = None;
                }
                if toggle.wanted != target {
                    return;
                }
                let toggle = state.toggles.remove(position);
                if let Err(error) = result
                    && toggle.remote != toggle.wanted
                {
                    if let Some(journal) = &mut state.journal {
                        journal.forget(uri);
                    }
                    if toggle.remote {
                        self.insert(effects, toggle.item, toggle.place);
                    } else {
                        self.take_out(effects, toggle.item);
                    }
                    self.emit(effects, AppEvent::Notice(Notice::ActionFailed(error)));
                }
            });
        }
    }

    fn insert(self: &Arc<Self>, effects: &mut Effects, item: MediaItem, place: Option<usize>) {
        let library = Arc::clone(self);
        effects.push(move || {
            let written = item.insert(library.ports.cache.as_ref(), place);
            library.written(item.kind(), written);
        });
    }

    fn take_out(self: &Arc<Self>, effects: &mut Effects, item: MediaItem) {
        let library = Arc::clone(self);
        effects.push(move || {
            let uri = item.uri();
            let place = item.place(library.ports.cache.as_ref()).ok().flatten();
            library.state.update(|state, _| {
                if let Some(toggle) = state.toggle_mut(&uri) {
                    toggle.place = toggle.place.or(place);
                }
            });
            library.written(item.kind(), library.ports.cache.remove(&uri));
        });
    }

    fn written(&self, kind: LibraryKind, result: PortResult<()>) {
        match result {
            Ok(()) => (self.ports.events)(AppEvent::LibraryChanged(kind)),
            Err(error) => log::warn!("the local library copy cannot be updated: {error}"),
        }
    }

    fn emit(&self, effects: &mut Effects, event: AppEvent) {
        let events = Arc::clone(&self.ports.events);
        effects.push(move || events(event));
    }

    /// Identifies the account the library belongs to, for work that outlives a sign-out.
    pub(super) fn generation(&self) -> u64 {
        self.state.read(|state| state.generation)
    }

    /// Lists a playlist the service just created for the user of `generation`.
    pub(super) fn playlist_created(self: &Arc<Self>, generation: u64, playlist: Playlist) {
        self.state.update(|state, effects| {
            if state.generation != generation {
                return;
            }
            if let Some(journal) = &mut state.journal {
                journal.put(playlist.clone().into());
            }
            self.insert(effects, playlist.into(), None);
        });
    }

    /// Takes the new description of a playlist, if it is in the library.
    pub(super) fn playlist_changed(self: &Arc<Self>, playlist: Playlist) {
        self.state.update(|state, effects| {
            if let Some(journal) = &mut state.journal {
                journal.update(playlist.clone().into());
            }
            let library = Arc::clone(self);
            effects.push(move || {
                let cache = library.ports.cache.as_ref();
                let Ok(mut listed) = cache.playlists() else { return };
                let known = listed.iter_mut().find(|other| other.id == playlist.id);
                if let Some(known) = known.filter(|known| **known != playlist) {
                    *known = playlist;
                    library.written(LibraryKind::Playlists, cache.replace_playlists(&listed));
                }
            });
        });
    }

    /// The local description of a playlist, when it is in the library.
    pub(super) fn listed_playlist(&self, id: &PlaylistId) -> Option<Playlist> {
        self.ports.cache.playlists().ok()?.into_iter().find(|playlist| playlist.id == *id)
    }

    /// Forgets everything, including what is being downloaded or sent.
    pub fn clear(self: &Arc<Self>) {
        self.state.update(|state, effects| {
            let old = std::mem::take(state);
            state.generation = old.generation + 1;
            for done in old.waiting {
                effects.push(move || done(Err(PortError::Unauthorized)));
            }
            let library = Arc::clone(self);
            effects.push(move || {
                let result = library.ports.cache.clear();
                for kind in [
                    LibraryKind::LikedTracks,
                    LibraryKind::Albums,
                    LibraryKind::Artists,
                    LibraryKind::Playlists,
                ] {
                    library.written(kind, result.clone());
                }
            });
        });
    }
}

// --- Synchronizing -----------------------------------------------------------------------------

impl Library {
    /// Brings the local copy up to date in the background, then calls `done`.
    ///
    /// Asked during a synchronization, waits for the end of that one. `Err(RateLimited)` tells when
    /// asking again makes sense: before that nothing is sent, and after it the download resumes
    /// where it stopped.
    pub fn sync(self: &Arc<Self>, done: impl FnOnce(PortResult<()>) + Send + 'static) {
        let now = self.ports.clock.monotonic();
        let start = self.state.update(|state, effects| {
            if !state.syncing && now < state.not_before {
                let retry_after = state.not_before.saturating_sub(now);
                effects.push(move || done(Err(PortError::RateLimited { retry_after })));
                return None;
            }
            state.waiting.push(Box::new(done));
            if std::mem::replace(&mut state.syncing, true) {
                return None;
            }
            if state.journal.is_none() {
                let mut journal = Journal::default();
                for toggle in &state.toggles {
                    if toggle.wanted {
                        journal.put(toggle.item.clone());
                    } else {
                        journal.drop(toggle.uri.clone());
                    }
                }
                state.journal = Some(journal);
            }
            Some((state.generation, state.paused.take().unwrap_or_default()))
        });
        if let Some((generation, downloads)) = start {
            let library = Arc::clone(self);
            self.ports.jobs.run(Box::new(move || library.run_sync(generation, downloads)));
        }
    }

    fn run_sync(self: &Arc<Self>, generation: u64, mut downloads: Downloads) {
        let result = self.download_all(generation, &mut downloads);
        let now = self.ports.clock.monotonic();
        self.state.update(|state, effects| {
            if state.generation != generation {
                return;
            }
            state.syncing = false;
            if let Err(PortError::RateLimited { retry_after }) = result {
                state.not_before = now + retry_after;
            }
            if result.as_ref().is_err_and(PortError::is_transient) {
                state.paused = Some(downloads);
            } else {
                state.journal = None;
            }
            for done in std::mem::take(&mut state.waiting) {
                let result = result.clone();
                effects.push(move || done(result));
            }
        });
    }

    /// Short listings first, so that thousands of liked tracks do not hold up the rest.
    fn download_all(
        self: &Arc<Self>,
        generation: u64,
        downloads: &mut Downloads,
    ) -> PortResult<()> {
        let mut outcome = Ok(());
        // A listing the service refuses to serve must not hide the others.
        let mut keep_going = |result: PortResult<()>| match result {
            Err(error) if error.is_transient() || error == PortError::Unauthorized => Err(error),
            Err(error) => {
                log::warn!("a library listing cannot be refreshed: {error}");
                outcome = Err(error);
                Ok(())
            }
            Ok(()) => Ok(()),
        };
        keep_going(self.download(generation, &mut downloads.playlists))?;
        keep_going(self.download(generation, &mut downloads.albums))?;
        keep_going(self.download(generation, &mut downloads.artists))?;
        keep_going(self.download(generation, &mut downloads.tracks))?;
        outcome
    }

    fn download<T: Listed>(
        self: &Arc<Self>,
        generation: u64,
        download: &mut Download<T>,
    ) -> PortResult<()> {
        loop {
            if self.generation() != generation {
                return Err(PortError::Unauthorized);
            }
            let cursor = match &download.step {
                Step::First => None,
                Step::At(cursor) => Some(cursor),
                Step::Done => return Ok(()),
            };
            let page = T::fetch(self.ports.remote.as_ref(), cursor)?;
            if matches!(download.step, Step::First) {
                download.total = page.total;
                if let Some(items) = self.unchanged(&page.items, page.total) {
                    self.store(generation, items, None);
                    download.step = Step::Done;
                    continue;
                }
            }
            for item in page.items {
                // The listing may grow while it is read, which shifts items to the next page.
                if download.seen.insert(item.uri()) {
                    download.items.push(item);
                }
            }
            download.step = page.next.map_or(Step::Done, Step::At);
            if matches!(download.step, Step::Done) {
                let items = std::mem::take(&mut download.items);
                let total = download.total.map_or(items.len(), |total| total as usize);
                let missing = total.saturating_sub(items.len());
                self.store(generation, items, Some(missing));
            }
        }
    }

    /// The up-to-date listing when its first page is enough to tell that nothing was added,
    /// removed or reordered; descriptions are then taken from that page.
    ///
    /// Playlists are always read to the end: one that changes stays where it is.
    fn unchanged<T: Listed>(&self, first: &[T], total: Option<u32>) -> Option<Vec<T>> {
        if T::KIND == LibraryKind::Playlists {
            return None;
        }
        let missing = self.state.read(|state| state.missing.get(&T::KIND).copied());
        let local = T::read(self.ports.cache.as_ref()).ok()?;
        let same = total? as usize == local.len() + missing.unwrap_or_default()
            && local.len() >= first.len()
            && local.iter().zip(first).all(|(local, remote)| local.uri() == remote.uri());
        same.then(|| first.iter().chain(&local[first.len()..]).cloned().collect())
    }

    fn store<T: Listed>(
        self: &Arc<Self>,
        generation: u64,
        mut items: Vec<T>,
        missing: Option<usize>,
    ) {
        self.state.update(|state, effects| {
            if state.generation != generation {
                return;
            }
            if let Some(missing) = missing {
                state.missing.insert(T::KIND, missing);
            }
            if let Some(journal) = &state.journal {
                journal.apply(&mut items);
            }
            let library = Arc::clone(self);
            effects.push(move || {
                let cache = library.ports.cache.as_ref();
                if T::read(cache).is_ok_and(|local| local == items) {
                    return;
                }
                library.written(T::KIND, T::replace(cache, &items));
            });
        });
    }
}
