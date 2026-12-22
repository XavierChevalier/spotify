use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sillon_domain::{EntryId, PlayQueue, QueueSnapshot};

use super::{
    PlaybackMode,
    core::{Core, Cx},
    queue::TrackedQueue,
    strategy::Playhead,
};
use crate::{
    PlaybackStatus,
    ports::{PortResult, StateStore},
};

const QUEUE_KEY: &str = "playback.queue";
const PROGRESS_KEY: &str = "playback.progress";

/// How often the position is saved while playing.
const INTERVAL: Duration = Duration::from_secs(15);

/// Saves the session so that the next run starts where this one stopped.
///
/// The queue, which can be large, is written apart from what changes all the time.
#[derive(Debug, Default)]
pub(super) struct Journal {
    queue_version: u64,
    progress: Progress,
    saved_at: Duration,
    unsaved: Batch,
    /// One job at a time, so that an old state never overwrites a newer one.
    writing: bool,
}

/// Where playback is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Progress {
    pub mode: PlaybackMode,
    entry: Option<EntryId>,
    position: Duration,
}

#[derive(Debug, Default)]
struct Batch {
    queue: Option<Arc<PlayQueue>>,
    progress: Option<Progress>,
}

/// What the last run left.
#[derive(Debug)]
pub(super) struct Saved {
    pub mode: Option<PlaybackMode>,
    pub queue: Option<TrackedQueue>,
    pub position: Duration,
}

impl Journal {
    /// Notes what changed since the last call and starts writing it if it matters.
    pub fn update(
        &mut self,
        mode: PlaybackMode,
        queue: &TrackedQueue,
        playhead: Playhead,
        cx: &mut Cx<'_>,
    ) {
        if queue.version() != self.queue_version {
            self.queue_version = queue.version();
            self.unsaved.queue = Some(queue.shared());
        }
        let entry = queue.current().map(|entry| entry.id);
        let position = playhead.position_at(cx.now);
        let progress = Progress { mode, entry, position };
        let moved = match playhead.status {
            PlaybackStatus::Playing => cx.now.saturating_sub(self.saved_at) >= INTERVAL,
            PlaybackStatus::Paused => position != self.progress.position,
            PlaybackStatus::Idle | PlaybackStatus::Buffering => false,
        };
        if moved || (mode, entry) != (self.progress.mode, self.progress.entry) {
            self.saved_at = cx.now;
            self.progress = progress.clone();
            self.unsaved.progress = Some(progress);
        }
        if !self.writing && !self.unsaved.is_empty() {
            self.writing = true;
            cx.job(write);
        }
    }

    fn next_batch(&mut self) -> Option<Batch> {
        let batch = std::mem::take(&mut self.unsaved);
        self.writing = !batch.is_empty();
        self.writing.then_some(batch)
    }
}

impl Batch {
    const fn is_empty(&self) -> bool {
        self.queue.is_none() && self.progress.is_none()
    }

    fn save(self, store: &dyn StateStore) {
        if let Some(queue) = self.queue {
            save(store, QUEUE_KEY, &queue.snapshot());
        }
        if let Some(progress) = self.progress {
            save(store, PROGRESS_KEY, &progress);
        }
    }
}

fn write(core: &Arc<Core>) {
    while let Some(batch) = core.update(|state, _| state.journal.next_batch()) {
        batch.save(&*core.ports.store);
    }
}

fn save(store: &dyn StateStore, key: &str, value: &impl Serialize) {
    match serde_json::to_string(value) {
        Ok(text) => warn_on_error(key, store.save(key, &text)),
        Err(error) => log::warn!("cannot serialize {key}: {error}"),
    }
}

/// Losing the session is a pity, not a reason to bother the user.
fn warn_on_error(key: &str, result: PortResult<()>) {
    if let Err(error) = result {
        log::warn!("cannot write {key}: {error}");
    }
}

impl Saved {
    pub fn load(store: &dyn StateStore) -> Self {
        let progress = load(store, PROGRESS_KEY, Some::<Progress>);
        let queue = load(store, QUEUE_KEY, |snapshot: QueueSnapshot| PlayQueue::restore(snapshot));
        let mut queue = queue.map(TrackedQueue::from);
        let mode = progress.as_ref().map(|progress| progress.mode);
        let mut position = Duration::ZERO;
        if let (Some(queue), Some(Progress { entry: Some(entry), position: saved, .. })) =
            (&mut queue, progress)
        {
            let is_current = queue.current().is_some_and(|current| current.id == entry);
            if is_current || queue.travel(|queue| queue.jump_to(entry)) {
                position = saved;
            }
        }
        Self { mode, queue, position }
    }
}

/// Reads a value, or deletes it when it makes no sense.
fn load<T: DeserializeOwned, U>(
    store: &dyn StateStore,
    key: &str,
    check: impl FnOnce(T) -> Option<U>,
) -> Option<U> {
    let text = match store.load(key) {
        Ok(text) => text?,
        Err(error) => {
            log::warn!("cannot read {key}: {error}");
            return None;
        }
    };
    let value = serde_json::from_str(&text).ok().and_then(check);
    if value.is_none() {
        log::warn!("{key} is corrupted: starting afresh");
        warn_on_error(key, store.delete(key));
    }
    value
}
