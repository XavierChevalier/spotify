//! In-app playback and the catalog facts the public Web API does not serve, through librespot.
//!
//! The crate has two halves. `live` talks to the service and decides nothing. Everything else
//! decides, on raw answers received through the `Service` trait, and is tested against an
//! in-memory service.
//!
//! Audio only plays with the key the service grants to the signed-in account. When the service
//! refuses one, [`TrackStreams::open`](sillon_application::ports::TrackStreams::open) returns
//! `NativePlaybackRefused` and stops there.

mod adapter;
mod audio;
mod audio_cache;
mod bounded;
mod credentials;
mod discovery;
mod error;
mod keeper;
mod live;
mod lyrics;
mod metadata;
mod service;
mod source;
#[cfg(test)]
mod testing;

pub use adapter::{LibrespotAdapter, LibrespotConfig};
pub use audio_cache::AudioCache;
