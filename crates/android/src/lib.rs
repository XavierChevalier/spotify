//! Android entry point. Kotlin hosts the window and the media service; Rust does the rest.
//!
//! [`system`] and [`command`] also compile on the development machine, where they are tested
//! against a real JVM. `bridge` and `app` need Android.

pub mod command;
pub mod system;

#[cfg(target_os = "android")]
mod app;
#[cfg(target_os = "android")]
mod bridge;
