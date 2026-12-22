//! Fakes of the ports, shared by the tests of every crate above the domain.
//!
//! These are working in-memory implementations, not mocks: tests assert on outcomes, not on
//! which calls were made.

mod auth;
mod catalog;
pub mod contract;
mod library;
mod platform;
mod player;
pub mod sample;
mod storage;

pub use auth::{
    FakeBrowser, FakeIdentity, FakeNativeSession, FakeRedirects, IdentityCall, NativeCall,
};
pub use catalog::{CatalogCall, FakeCatalog};
pub use library::{FakeRemoteLibrary, LibraryCall, Script};
pub use platform::{FakeClock, FixedEntropy, InlineJobs, QueuedJobs, RecordedEvents};
pub use player::{EngineLoad, FakeEngine, FakeMediaSession, FakePlayerApp, FakeRadio, FakeRemote};
pub use storage::{MemoryLibraryCache, MemoryPageCache, MemorySecrets, MemoryState};
