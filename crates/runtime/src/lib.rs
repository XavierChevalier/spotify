//! Composition root: the only place that knows every adapter.

mod artwork;
mod clock;
mod jobs;

pub use artwork::{ArtworkCache, Download, HttpsDownload};
pub use clock::{SystemClock, SystemEntropy};
pub use jobs::{Order, WorkerPool};
