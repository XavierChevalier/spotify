//! Behavior of the library use cases over a simulated account and catalog.

mod browse;
mod collection;
mod home;
mod playlists;
mod search;

use std::sync::Arc;

use parking_lot::Mutex;
use sillon_domain::{MediaUri, Track};

use super::{Library, LibraryPorts, Pages};
use crate::{
    AppEvent, Notice,
    ports::{JobRunner, LibraryKind, PortError, PortResult},
    testing::{
        FakeCatalog, FakeClock, FakeRemoteLibrary, MemoryLibraryCache, MemoryPageCache,
        MemoryState, QueuedJobs, RecordedEvents,
    },
};

/// Everything around the use cases. Jobs wait until the test runs them.
struct World {
    clock: Arc<FakeClock>,
    jobs: Arc<QueuedJobs>,
    events: RecordedEvents,
    remote: Arc<FakeRemoteLibrary>,
    catalog: Arc<FakeCatalog>,
    cache: Arc<MemoryLibraryCache>,
    page_cache: Arc<MemoryPageCache>,
    state: Arc<MemoryState>,
    pages: Arc<Pages>,
    library: Arc<Library>,
}

impl World {
    fn new() -> Self {
        let clock = Arc::new(FakeClock::default());
        let jobs = Arc::new(QueuedJobs::default());
        let events = RecordedEvents::default();
        let remote = Arc::new(FakeRemoteLibrary::default());
        let cache = Arc::new(MemoryLibraryCache::default());
        let page_cache = Arc::new(MemoryPageCache::default());
        let library = Library::new(LibraryPorts {
            remote: remote.clone(),
            cache: cache.clone(),
            clock: clock.clone(),
            jobs: jobs.clone(),
            events: events.sink(),
        });
        let pages = Pages::new(page_cache.clone(), clock.clone());
        let (catalog, state) = (Arc::default(), Arc::default());
        Self { clock, jobs, events, remote, catalog, cache, page_cache, state, pages, library }
    }

    fn jobs(&self) -> Arc<dyn JobRunner> {
        self.jobs.clone()
    }

    /// Synchronizes to the end and returns how it went.
    fn sync(&self) -> PortResult<()> {
        let results = Received::default();
        self.library.sync(results.once());
        self.jobs.run_all();
        results.only()
    }

    /// Listings announced as changed since the last call.
    fn changes(&self) -> Vec<LibraryKind> {
        let events = self.events.take();
        let kinds = events.into_iter().filter_map(|event| match event {
            AppEvent::LibraryChanged(kind) => Some(kind),
            _ => None,
        });
        kinds.collect()
    }

    /// Notices sent since the last call.
    fn notices(&self) -> Vec<Notice> {
        let events = self.events.take();
        let notices = events.into_iter().filter_map(|event| match event {
            AppEvent::Notice(notice) => Some(notice),
            _ => None,
        });
        notices.collect()
    }
}

/// Collects what a callback receives.
struct Received<T>(Arc<Mutex<Vec<T>>>);

impl<T> Default for Received<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: Send + 'static> Received<T> {
    fn once(&self) -> impl FnOnce(T) + Send + 'static {
        let values = Arc::clone(&self.0);
        move |value| values.lock().push(value)
    }

    fn sink(&self) -> Arc<dyn Fn(T) + Send + Sync> {
        let values = Arc::clone(&self.0);
        Arc::new(move |value| values.lock().push(value))
    }

    /// Values received since the last call.
    fn take(&self) -> Vec<T> {
        std::mem::take(&mut self.0.lock())
    }

    /// The single value received since the last call.
    fn only(&self) -> T {
        let mut values = self.take();
        assert_eq!(values.len(), 1, "number of values received");
        values.remove(0)
    }
}

fn ids(tracks: &[Track]) -> Vec<&str> {
    tracks.iter().map(|track| track.id.as_str()).collect()
}

fn uri(text: &str) -> MediaUri {
    format!("spotify:{text}").parse().unwrap()
}

fn failed(error: PortError) -> Notice {
    Notice::ActionFailed(error)
}
