use std::path::PathBuf;

use sillon_storage::Database;
use tempfile::TempDir;

/// Large enough never to evict anything by accident.
pub const PAGE_BUDGET: u64 = 1_000_000;

/// A database file in its own directory, removed at the end of the test.
pub struct Disk {
    pub path: PathBuf,
    _directory: TempDir,
}

impl Disk {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        Self { path: directory.path().join("sillon.db"), _directory: directory }
    }

    pub fn open(&self) -> Database {
        Database::open(&self.path, PAGE_BUDGET).unwrap()
    }

    /// Direct access, to prepare situations the ports cannot create.
    pub fn raw(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.path).unwrap()
    }
}

/// Checks a behavior on a file (several connections) and in memory (a single one).
pub fn everywhere(behavior: impl Fn(&Database)) {
    behavior(&Disk::new().open());
    behavior(&Database::in_memory(PAGE_BUDGET).unwrap());
}
