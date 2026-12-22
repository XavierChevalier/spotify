//! Effects. All of them work in place on interleaved stereo and keep no reference to time.

mod equalizer;
mod limiter;
mod ramp;

pub use equalizer::Equalizer;
pub use limiter::Limiter;
pub use ramp::Ramp;
