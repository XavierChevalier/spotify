use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;

use crate::{
    AppEvent, EventSink,
    ports::{Clock, Entropy, Job, JobRunner},
};

/// A clock that only moves when told to.
#[derive(Debug, Default)]
pub struct FakeClock {
    elapsed_ms: AtomicU64,
}

impl FakeClock {
    /// Arbitrary wall-clock time at which every test starts (2026-01-01T00:00:00Z).
    pub const EPOCH_MS: u64 = 1_767_225_600_000;

    pub fn advance(&self, by: Duration) {
        self.elapsed_ms.fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn monotonic(&self) -> Duration {
        Duration::from_millis(self.elapsed_ms.load(Ordering::SeqCst))
    }

    fn unix_ms(&self) -> u64 {
        Self::EPOCH_MS + self.elapsed_ms.load(Ordering::SeqCst)
    }
}

/// Predictable "randomness": 1, 2, 3… Never use outside tests.
#[derive(Debug, Default)]
pub struct FixedEntropy(AtomicU64);

impl Entropy for FixedEntropy {
    fn fill(&self, bytes: &mut [u8]) {
        for byte in bytes {
            *byte = (self.0.fetch_add(1, Ordering::SeqCst) + 1) as u8;
        }
    }
}

/// Runs jobs at once, on the calling thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct InlineJobs;

impl JobRunner for InlineJobs {
    fn run(&self, job: Job) {
        job();
    }
}

/// Holds jobs until the test runs them: makes "while it is loading" testable.
#[derive(Default)]
pub struct QueuedJobs(Mutex<VecDeque<Job>>);

impl std::fmt::Debug for QueuedJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "QueuedJobs({} waiting)", self.0.lock().len())
    }
}

impl QueuedJobs {
    /// Runs the oldest waiting job. Returns `false` when there was none.
    pub fn run_one(&self) -> bool {
        let job = self.0.lock().pop_front();
        job.map(|job| job()).is_some()
    }

    /// Runs jobs, and those they start, until none is left.
    pub fn run_all(&self) {
        while self.run_one() {}
    }
}

impl JobRunner for QueuedJobs {
    fn run(&self, job: Job) {
        self.0.lock().push_back(job);
    }
}

/// Collects the events sent by a use case.
#[derive(Clone, Debug, Default)]
pub struct RecordedEvents(Arc<Mutex<Vec<AppEvent>>>);

impl RecordedEvents {
    pub fn sink(&self) -> EventSink {
        let events = Arc::clone(&self.0);
        Arc::new(move |event| events.lock().push(event))
    }

    /// Events received since the last call.
    pub fn take(&self) -> Vec<AppEvent> {
        std::mem::take(&mut self.0.lock())
    }
}
