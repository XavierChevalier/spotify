//! Use cases of Sillon and the ports they depend on.
//!
//! This crate knows *what* the application does. *How* (HTTP, SQLite, librespot, Android) lives in
//! adapter crates that implement [`ports`].

mod event;
pub mod ports;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use event::{
    AccountState, AppEvent, Capabilities, EventSink, Notice, Output, PlaybackSnapshot,
    PlaybackStatus,
};
