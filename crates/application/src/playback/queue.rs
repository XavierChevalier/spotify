use std::{
    ops::Deref,
    sync::{Arc, OnceLock},
};

use sillon_domain::{PlayQueue, QueueEntry, Track, TrackId};

use super::strategy::Place;

/// A play queue that is cheap to copy and knows when it is worth showing or saving again.
#[derive(Clone, Debug, Default)]
pub(super) struct TrackedQueue {
    queue: Arc<PlayQueue>,
    upcoming: OnceLock<Arc<[QueueEntry]>>,
    /// Changes with the content of the queue, not when playback moves along the context: a queue
    /// can hold thousands of tracks, saving it on each track would wear the storage out.
    version: u64,
}

impl Deref for TrackedQueue {
    type Target = PlayQueue;

    fn deref(&self) -> &PlayQueue {
        &self.queue
    }
}

impl From<PlayQueue> for TrackedQueue {
    fn from(queue: PlayQueue) -> Self {
        Self { queue: Arc::new(queue), upcoming: OnceLock::new(), version: 0 }
    }
}

impl TrackedQueue {
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub fn shared(&self) -> Arc<PlayQueue> {
        Arc::clone(&self.queue)
    }

    pub fn edit(&mut self) -> &mut PlayQueue {
        self.upcoming.take();
        self.version += 1;
        Arc::make_mut(&mut self.queue)
    }

    /// Changes the current entry. Returns whether `step` found one.
    pub fn travel(
        &mut self,
        step: impl for<'q> FnOnce(&'q mut PlayQueue) -> Option<&'q QueueEntry>,
    ) -> bool {
        self.upcoming.take();
        let manual = self.queue.manual_len();
        let moved = step(Arc::make_mut(&mut self.queue)).is_some();
        if self.queue.manual_len() != manual {
            self.version += 1;
        }
        moved
    }

    /// Adds tracks by hand, keeping their order.
    pub fn enqueue_all(&mut self, tracks: Vec<Arc<Track>>, place: Place) {
        let queue = self.edit();
        match place {
            Place::Last => tracks.into_iter().for_each(|track| _ = queue.enqueue(track)),
            Place::Next => {
                tracks.into_iter().rev().for_each(|track| _ = queue.enqueue_next(track));
            }
        }
    }

    /// Everything that follows the current entry.
    pub fn following(&self) -> Arc<[QueueEntry]> {
        Arc::clone(self.upcoming.get_or_init(|| self.queue.upcoming().cloned().collect()))
    }

    pub fn current_track(&self) -> Option<&TrackId> {
        self.current().map(|entry| &entry.track.id)
    }

    /// Nothing after the current track but, maybe, tracks added by hand.
    pub fn is_context_over(&self) -> bool {
        self.queue.upcoming().nth(self.manual_len()).is_none()
    }

    /// Marks this copy as newer than `other`, whatever their history.
    pub fn supersede(&mut self, other: &Self) {
        self.version = self.version.max(other.version) + 1;
    }
}
