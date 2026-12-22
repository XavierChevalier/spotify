use std::{collections::HashMap, sync::Arc, time::Duration};

use parking_lot::Mutex;
use serde::{Serialize, de::DeserializeOwned};

use super::sequencer::Sequencer;
use crate::ports::{Clock, JobRunner, PageCache, PortError, PortResult};

/// Receives a page, possibly twice: what is known at once, then what the service says if it
/// differs. An error only comes when there is nothing to show.
///
/// Called on the asking thread first, then on a worker.
pub type Delivery<T> = Arc<dyn Fn(PortResult<T>) + Send + Sync>;

/// Told how a refresh the user asked for ended, after its content if it brought any. An error that
/// leaves the page as it was is told here only.
pub type Ending = Arc<dyn Fn(PortResult<()>) + Send + Sync>;

/// Moment at which a page started to be fetched or edited.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ticket(u64);

#[derive(Default)]
struct State {
    /// Orders fetches, edits and erasures.
    now: u64,
    cleared_at: u64,
    edited_at: HashMap<String, u64>,
    /// Pages whose edits have not all reached the service.
    held: Vec<String>,
}

impl State {
    fn tick(&mut self) -> u64 {
        self.now += 1;
        self.now
    }

    fn holds(&self, key: &str) -> bool {
        self.held.iter().any(|held| held == key)
    }
}

/// Pages kept from one visit to the next, on disk.
///
/// Knows which of two versions of a page is the right one: a fetch that started before an edit
/// never overwrites it, and nothing is written back once the user has signed out.
pub struct Pages {
    cache: Arc<dyn PageCache>,
    clock: Arc<dyn Clock>,
    state: Sequencer<State>,
}

impl Pages {
    pub fn new(cache: Arc<dyn PageCache>, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self { cache, clock, state: Sequencer::new(State::default()) })
    }

    /// Erases every page.
    pub fn clear(&self) {
        self.state.update(|state, effects| {
            state.cleared_at = state.tick();
            let cache = Arc::clone(&self.cache);
            effects.push(move || {
                if let Err(error) = cache.clear() {
                    log::warn!("the page cache cannot be erased: {error}");
                }
            });
        });
    }

    /// The page and its age. One that cannot be read (older format) counts as absent.
    pub(super) fn read<T: DeserializeOwned>(&self, key: &str) -> Option<(T, Duration)> {
        let entry = self.cache.get(key, self.clock.unix_ms());
        let entry = entry.inspect_err(|error| log::warn!("a page cannot be read: {error}"));
        let (text, age_ms) = entry.ok().flatten()?;
        let page = serde_json::from_str(&text).ok()?;
        Some((page, Duration::from_millis(age_ms)))
    }

    /// Taken before a fetch or an edit starts.
    pub(super) fn ticket(&self) -> Ticket {
        self.state.update(|state, _| Ticket(state.tick()))
    }

    /// Keeps a fetched page. Returns `false`, and drops it, when it was edited or everything was
    /// erased since `ticket`: the fetch may have read the older content.
    pub(super) fn store<T: Serialize>(&self, ticket: Ticket, key: &str, page: &T) -> bool {
        let write = self.write(key, serialize(page));
        self.state.update(|state, effects| {
            let edited_at = state.edited_at.get(key).copied().unwrap_or_default();
            let current = ticket.0 > edited_at.max(state.cleared_at) && !state.holds(key);
            if current {
                effects.push(write);
            }
            current
        })
    }

    /// Replaces a page by its edited version, unless everything was erased since `ticket`.
    pub(super) fn rewrite<T: Serialize>(&self, ticket: Ticket, key: &str, page: &T) {
        let write = self.write(key, serialize(page));
        self.state.update(|state, effects| {
            let now = state.tick();
            state.edited_at.insert(key.to_owned(), now);
            if ticket.0 > state.cleared_at {
                effects.push(write);
            }
        });
    }

    fn write(&self, key: &str, text: PortResult<String>) -> impl FnOnce() + Send + use<> {
        let (cache, clock, key) =
            (Arc::clone(&self.cache), Arc::clone(&self.clock), key.to_owned());
        move || {
            let written = text.and_then(|text| cache.put(&key, &text, clock.unix_ms()));
            if let Err(error) = written {
                log::warn!("a page cannot be kept: {error}");
            }
        }
    }

    /// From now on fetched versions of the page are ignored, until [`release`](Self::release).
    pub(super) fn hold(&self, key: &str) {
        self.state.update(|state, _| state.held.push(key.to_owned()));
    }

    pub(super) fn release(&self, key: &str) {
        self.state.update(|state, _| {
            state.held.retain(|held| held != key);
            let now = state.tick();
            state.edited_at.insert(key.to_owned(), now);
        });
    }

    pub(super) fn is_held(&self, key: &str) -> bool {
        self.state.read(|state| state.holds(key))
    }
}

fn serialize<T: Serialize>(page: &T) -> PortResult<String> {
    serde_json::to_string(page).map_err(|error| PortError::Storage(error.to_string()))
}

/// A page as fetched.
pub(super) struct Fetched<T> {
    pub page: T,
    /// Whether it is worth keeping. Otherwise it is only good enough when there is nothing else.
    pub complete: bool,
    /// Why a part is missing or old, when it may come another time.
    pub setback: Option<PortError>,
}

struct Waiter<T> {
    shown: Option<T>,
    deliver: Delivery<T>,
    ending: Option<Ending>,
}

/// One kind of page, shown from the cache first and refreshed when it is no longer fresh.
pub(super) struct Shelf<T> {
    pages: Arc<Pages>,
    jobs: Arc<dyn JobRunner>,
    /// Who waits for each page being fetched.
    fetches: Mutex<HashMap<String, Vec<Waiter<T>>>>,
}

impl<T: Serialize + DeserializeOwned + Clone + PartialEq + Send + 'static> Shelf<T> {
    pub fn new(pages: &Arc<Pages>, jobs: &Arc<dyn JobRunner>) -> Arc<Self> {
        let (pages, jobs) = (Arc::clone(pages), Arc::clone(jobs));
        Arc::new(Self { pages, jobs, fetches: Mutex::default() })
    }

    /// `is_fresh` gets the kept page and its age. It has no say when there is an `ending`: the user
    /// insists. Requests for the same page share one `fetch`.
    pub fn show(
        self: &Arc<Self>,
        key: String,
        deliver: Delivery<T>,
        ending: Option<Ending>,
        is_fresh: impl FnOnce(&T, Duration) -> bool,
        fetch: impl FnOnce() -> PortResult<Fetched<T>> + Send + 'static,
    ) {
        let kept = self.pages.read::<T>(&key);
        if let Some((page, age)) = &kept {
            deliver(Ok(page.clone()));
            if ending.is_none() && is_fresh(page, *age) {
                return;
            }
        }
        let waiter = Waiter { shown: kept.map(|(page, _)| page), deliver, ending };
        let first = {
            let mut fetches = self.fetches.lock();
            let waiting = fetches.entry(key.clone()).or_default();
            waiting.push(waiter);
            waiting.len() == 1
        };
        if first {
            let shelf = Arc::clone(self);
            self.jobs.run(Box::new(move || shelf.fetch(&key, fetch)));
        }
    }

    fn fetch(&self, key: &str, fetch: impl FnOnce() -> PortResult<Fetched<T>>) {
        let ticket = self.pages.ticket();
        let answer = fetch();
        // Anything else than a complete, current page must not replace what is on screen.
        let better = answer
            .as_ref()
            .is_ok_and(|fetched| fetched.complete && self.pages.store(ticket, key, &fetched.page));
        let outcome = match &answer {
            Ok(fetched) => fetched.setback.clone().map_or(Ok(()), Err),
            Err(error) => Err(error.clone()),
        };
        let waiting = self.fetches.lock().remove(key).unwrap_or_default();
        for Waiter { shown, deliver, ending } in waiting {
            match (&answer, shown) {
                (Ok(fetched), Some(shown)) if better && fetched.page != shown => {
                    deliver(Ok(fetched.page.clone()));
                }
                (Ok(fetched), None) => deliver(Ok(fetched.page.clone())),
                (Err(error), None) => deliver(Err(error.clone())),
                (_, Some(_)) => {}
            }
            if let Some(ending) = ending {
                ending(outcome.clone());
            }
        }
    }
}
