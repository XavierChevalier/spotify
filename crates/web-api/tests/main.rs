//! The adapters against a real HTTP server on this machine.

// Clippy only knows that `#[test]` functions may panic, not the helpers around them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catalog;
mod client;
mod library;
mod oauth;
mod player;
mod playlists;
mod redirect;
mod support;
