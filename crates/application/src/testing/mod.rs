//! Fakes of the ports, shared by the tests of every crate above the domain.
//!
//! These are working in-memory implementations, not mocks: tests assert on outcomes, not on
//! which calls were made.

mod platform;
pub mod sample;

pub use platform::{FakeClock, FixedEntropy, InlineJobs, QueuedJobs, RecordedEvents};
