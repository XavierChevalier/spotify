//! Playing music: one facade, [`Player`], over two ways of producing sound.
//!
//! Decisions are taken under a lock and never call the outside: they push *effects*, which are
//! made in order once the lock is released. A port, a sink or a callback can therefore call the
//! player back, from any thread, without deadlock (see `core`).
//!
//! What a command does depends on the active `Strategy`: `InAppPlayback` drives the audio engine,
//! `RemotePlayback` drives a device of the account. What is common to both (choice of the
//! strategy, sleep timer, autoplay, interruptions, persistence, events) lives in `State`.

mod choice;
mod core;
mod in_app;
mod journal;
mod player;
mod publisher;
mod queue;
mod radio;
mod remote;
mod sleep;
mod state;
mod strategy;
#[cfg(test)]
mod tests;

pub use choice::PlaybackMode;
pub use player::{Player, PlayerPorts};
pub use sleep::SleepTimer;
