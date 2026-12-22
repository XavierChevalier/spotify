use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use sillon_domain::{EntryId, MediaUri, Track, TrackId};

use super::{core::Cx, queue::TrackedQueue};
use crate::ports::{PortError, PortResult};

/// How many tracks to remember in order not to suggest them again.
const RECENT: usize = 100;

/// Similar tracks, fetched to go on when a context ends or to be played on their own.
#[derive(Debug)]
pub(super) struct Radio {
    /// Whether to go on when a context ends.
    pub autoplay: bool,
    unsupported: bool,
    /// Changes when the user chooses something else: a radio that comes later is not wanted.
    wish: Wish,
    /// The context a continuation is being fetched for.
    fetching: Option<ContextId>,
    /// The last attempt: at most one when an entry starts and one when its end comes near.
    tried: Option<Attempt>,
    /// Most recent last.
    recent: VecDeque<TrackId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Wish(u64);

/// Tells one start of a context from another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ContextId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Attempt {
    pub entry: EntryId,
    pub end_is_near: bool,
}

impl Default for Radio {
    fn default() -> Self {
        Self {
            autoplay: true,
            unsupported: false,
            wish: Wish::default(),
            fetching: None,
            tried: None,
            recent: VecDeque::new(),
        }
    }
}

impl Radio {
    pub fn is_fetching(&self, context: ContextId) -> bool {
        self.fetching == Some(context)
    }

    pub const fn new_wish(&mut self) -> Wish {
        self.wish.0 += 1;
        self.wish
    }

    pub fn is_current(&self, wish: Wish) -> bool {
        self.wish == wish
    }

    pub fn remember(&mut self, track: &TrackId) {
        if self.recent.back() == Some(track) {
            return;
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(track.clone());
    }

    /// Fetches what could follow `seed` in `context`, unless that was already tried.
    pub fn fetch(&mut self, context: ContextId, seed: MediaUri, attempt: Attempt, cx: &mut Cx<'_>) {
        let busy = self.is_fetching(context) || self.tried == Some(attempt);
        if !self.autoplay || self.unsupported || busy {
            return;
        }
        self.tried = Some(attempt);
        self.fetching = Some(context);
        cx.job(move |core| {
            let answer = core.ports.radio.similar_tracks(&seed);
            core.update(|state, cx| state.on_more_tracks(context, answer, cx));
        });
    }

    /// What is worth adding to `queue`: neither in it nor played recently. A failure gives
    /// nothing: the music just ends, as it would without autoplay.
    pub fn select(
        &mut self,
        answer: PortResult<Vec<Track>>,
        queue: &TrackedQueue,
    ) -> Vec<Arc<Track>> {
        self.fetching = None;
        let tracks = match answer {
            Ok(tracks) => tracks,
            Err(error) => {
                self.unsupported |= error == PortError::Unsupported;
                log::debug!("no similar tracks: {error}");
                return Vec::new();
            }
        };
        let snapshot = queue.snapshot();
        let mut known: HashSet<&TrackId> =
            snapshot.context_track_ids().chain(&self.recent).collect();
        let fresh = tracks.iter().filter(|track| known.insert(&track.id));
        fresh.cloned().map(Arc::new).collect()
    }
}
