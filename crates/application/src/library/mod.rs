//! The library of the user and the pages of the catalog.
//!
//! Everything here answers from the local copy first and follows the service in the background.

/// Prints only the name: ports are trait objects, and what a use case holds is private.
macro_rules! opaque_debug {
    ($($type:ident),*) => {$(
        impl std::fmt::Debug for $type {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(stringify!($type))
            }
        }
    )*};
}
pub(crate) use opaque_debug;

mod browse;
mod collection;
mod home;
mod item;
mod journal;
mod pages;
mod playlists;
mod search;
mod sequencer;

pub use browse::{ArtistPage, Browse, BrowsePorts, HiddenPlaylists};
pub use collection::{Library, LibraryPorts};
pub(crate) use home::RESUME_KEY;
pub use home::{Home, HomeItem, HomePage, HomePorts, HomeSection, HomeSectionKind};
pub use item::MediaItem;
pub use pages::{Delivery, Ending, Pages};
pub use playlists::{PlaylistEdit, PlaylistSink, Playlists, PlaylistsPorts};
pub(crate) use search::RECENT_SEARCHES_KEY;
pub use search::{Search, SearchPorts, SearchSink, SearchStatus, SearchView};
pub(crate) use sequencer::{Effects, Sequencer};

#[cfg(test)]
mod tests;

opaque_debug!(Library, LibraryPorts, Pages, Playlists, PlaylistsPorts);
opaque_debug!(Browse, BrowsePorts, Search, SearchPorts, Home, HomePorts);
