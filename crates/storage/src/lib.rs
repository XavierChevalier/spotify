//! SQLite storage: the local copy of the library, the page cache and the application state.
//!
//! [`Database`] implements three ports of the application: `LibraryCache`, `PageCache` and
//! `StateStore`. Secrets do not belong here: they go to the platform keystore.
//!
//! # Schema
//!
//! A listing is always read whole and an item is always written whole, so an item is one row with
//! the JSON of its entity next to the few columns SQL needs: its kind, its URI, its rank in the
//! listing and the normalized names it is searched by. The four kinds share one table, hence one
//! implementation, and one query to tell which items of a screen are in the library.
//!
//! - Fully normalized tables would need three joins per track and rebuild artists, artwork and
//!   albums row by row, for relations no screen queries.
//! - One JSON document per listing would load slightly faster, but every like would rewrite
//!   megabytes and search would need a second copy of the data.
//!
//! Replacing a listing writes only the rows that differ. Ranks grow towards the top and may have
//! gaps, so that adding or removing an item leaves the others untouched.
//!
//! The JSON is the serialized form of the domain entities. A change that makes old payloads
//! unreadable needs a migration that empties `library_item`; the next sync fills it again.
//!
//! # Search
//!
//! An FTS5 index maps word prefixes to candidates. `sillon_domain::match_quality` then decides
//! which ones match and in what order, exactly like everywhere else in Sillon.
//!
//! # Threads
//!
//! One connection writes and a few read. Thanks to the write-ahead log, readers see the last
//! committed state and never wait, however long a sync takes. Writers wait for each other.
//!
//! # Damage
//!
//! Everything here is either a copy or a convenience, so a file that is damaged or that comes
//! from a newer version is replaced by an empty one, even in the middle of a session. The state
//! table is lost with it, which the log says.

mod library;
mod pages;
mod schema;
mod state;
mod store;

use std::path::Path;

use sillon_application::ports::PortResult;

use pages::PageUsage;
use store::Store;

/// The storage of Sillon. Share it in an `Arc`: one instance per file and per process.
#[derive(Debug)]
pub struct Database {
    store: Store,
    pages: PageUsage,
}

impl Database {
    /// Opens or creates a file, along with its directory. `page_budget` is the most bytes of text
    /// the page cache may hold.
    ///
    /// Fails only when the system refuses to provide a file (disk full, permissions…). Sillon can
    /// then run on [`in_memory`](Self::in_memory).
    pub fn open(path: &Path, page_budget: u64) -> PortResult<Self> {
        Ok(Self { store: Store::open(path)?, pages: PageUsage::new(page_budget) })
    }

    /// A database that is forgotten when dropped.
    pub fn in_memory(page_budget: u64) -> PortResult<Self> {
        Ok(Self { store: Store::in_memory()?, pages: PageUsage::new(page_budget) })
    }
}
