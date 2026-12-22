//! The official Spotify Web API and its OAuth flow, behind the ports of `sillon_application`.
//!
//! - [`ApiClient`] implements the catalog, library, playlist, history and remote player ports.
//! - [`Accounts`] builds the authorization addresses and trades codes for tokens (PKCE).
//! - [`Redirects`] receives the redirect that ends an authorization.
//!
//! Field names and endpoints are those of December 2026. The names used before are accepted too,
//! and nothing but identifiers and names is required: the service keeps removing fields.

mod catalog;
mod client;
mod dto;
mod http;
mod library;
mod oauth;
pub mod parse;
mod player;
mod playlists;
mod redirect;
mod retry;

pub use client::{API_URL, ApiClient};
pub use oauth::{
    ACCOUNT_REDIRECT_URI, ACCOUNTS_URL, Accounts, IN_APP_CLIENT_ID, IN_APP_REDIRECT_URI,
    is_valid_client_id,
};
pub use redirect::Redirects;
