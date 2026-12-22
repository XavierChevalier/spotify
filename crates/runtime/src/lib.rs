//! Composition root: the only place that knows every adapter.
//!
//! A program that shows Sillon does three things:
//! 1. creates a [`mailbox`], the way in for everything that happens outside;
//! 2. opens the [`Core`] on what its [`Platform`] offers;
//! 3. launches it with the view to draw on.

mod artwork;
mod clock;
mod core;
mod host;
mod jobs;
mod logging;
mod mailbox;

pub use artwork::{ArtworkCache, Download, HttpsDownload};
pub use clock::{SystemClock, SystemEntropy};
pub use core::{Core, Endpoints, MediaSessionFactory, Platform, Running};
pub use jobs::{Order, WorkerPool};
pub use logging::Discreet;
pub use mailbox::{Inbox, Mailbox, mailbox};
