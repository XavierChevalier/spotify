//! In-app audio engine: decoding, effects, gapless joins, crossfades and output.
//!
//! ```text
//!  worker threads            engine thread                          device callback
//!  TrackReader ──blocks──▶ Mixer ─▶ Master ──ring buffer──▶ Outlet ─▶ speaker
//!  (network, decoding)     (joins,   (output rate,          (volume, fades,
//!                           effects)  limiter)               flush)
//! ```
//!
//! Everything but [`Engine`] is free of threads and clocks, so it can be tested and measured
//! offline. The crate does not know where bytes come from: it consumes the port
//! [`TrackStreams`](sillon_application::ports::TrackStreams).

#![cfg_attr(test, allow(clippy::float_cmp))]

pub mod decoder;
mod dsp;
mod engine;
pub mod master;
pub mod mixer;
pub mod outlet;
pub mod output;
pub mod pcm;
mod reader;
mod resample;
#[cfg(test)]
mod test_support;

pub use engine::Engine;
