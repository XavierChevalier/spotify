//! Behavior of the store through its ports, on real files and in memory.
//!
//! One binary for every module: linking SQLite once keeps the suite quick to build.

// Helpers are outside `#[test]` functions, where clippy.toml does not apply.
#![allow(clippy::unwrap_used)]

mod concurrency;
mod library;
mod model;
mod pages;
mod recovery;
mod state;
mod support;
