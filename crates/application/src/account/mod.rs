//! Who is signed in, with what rights, and how they like the app to behave.

mod preferences;
mod redirect;
mod session;
mod sign_in;
mod tokens;
mod vault;

#[cfg(test)]
mod tests;

pub use preferences::{Language, Preferences, PreferencesStore};
pub use sign_in::{Account, AccountPorts};
pub use tokens::{AccountTokens, TokenPorts};
pub use vault::SECRET_NAMES;

crate::library::opaque_debug!(Account, AccountPorts, AccountTokens, TokenPorts, PreferencesStore);
