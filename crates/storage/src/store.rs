//! Connections, transactions, and recovery from an unusable file.

use std::{
    ffi::OsString,
    fmt::Display,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use parking_lot::{Mutex, MutexGuard, RwLock};
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};
use sillon_application::ports::{PortError, PortResult};

use crate::schema;

/// The core thread and two workers can read at the same time.
const READERS: usize = 3;
/// Only met when another process holds the file: inside this one, a mutex queues the writers.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);
/// Above the number of distinct statements of this crate: none is ever compiled twice.
const CACHED_STATEMENTS: usize = 32;

/// A database that is always usable: when its file is not, a fresh one takes its place.
#[derive(Debug)]
pub struct Store {
    /// `None` in memory.
    path: Option<PathBuf>,
    /// Locked for writing only while the file is being replaced.
    connections: RwLock<Connections>,
}

impl Store {
    pub fn open(path: &Path) -> PortResult<Self> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).map_err(|error| failure(&error))?;
        }
        let connections = match Connections::open(path) {
            Err(OpenError::Unusable(reason)) => {
                warn_replaced(&reason);
                delete_files(path).map_err(|error| failure(&error))?;
                Connections::open(path)
            }
            other => other,
        };
        Ok(Self { path: Some(path.to_owned()), connections: RwLock::new(connections?) })
    }

    pub fn in_memory() -> PortResult<Self> {
        Ok(Self { path: None, connections: RwLock::new(Connections::in_memory()?) })
    }

    /// Runs queries on one consistent state of the database. Never waits for a writer.
    pub fn read<T>(
        &self,
        query: impl Fn(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> PortResult<T> {
        self.run(|connections| query(&connections.reader().transaction()?))
    }

    /// Runs changes that are all kept, or none when one fails.
    pub fn write<T>(
        &self,
        change: impl Fn(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> PortResult<T> {
        self.run(|connections| {
            let mut writer = connections.writer.lock();
            let transaction = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = change(&transaction)?;
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Damage deep inside a file only shows when that part is read. The operation is then tried
    /// again on a fresh file.
    fn run<T>(&self, operation: impl Fn(&Connections) -> rusqlite::Result<T>) -> PortResult<T> {
        let connections = self.connections.read();
        let damage = match operation(&connections) {
            Err(error) if is_damage(&error) => error,
            result => return result.map_err(|error| failure(&error)),
        };
        let damaged = connections.generation;
        drop(connections);
        self.start_afresh(damaged, &damage)?;
        operation(&self.connections.read()).map_err(|error| failure(&error))
    }

    fn start_afresh(&self, damaged: u64, damage: &rusqlite::Error) -> PortResult<()> {
        let mut connections = self.connections.write();
        if connections.generation != damaged {
            // Another thread hit the same damage and has already dealt with it.
            return Ok(());
        }
        warn_replaced(&damage.to_string());
        // SQLite requires every connection to be closed before its file is deleted. If no new
        // file can be created, the application goes on in memory.
        *connections = Connections::in_memory()?;
        connections.generation = damaged + 1;
        if let Some(path) = &self.path {
            delete_files(path).map_err(|error| failure(&error))?;
            *connections = Connections { generation: damaged + 1, ..Connections::open(path)? };
        }
        Ok(())
    }
}

/// One connection writes, the others read: with a write-ahead log they do not wait for it.
#[derive(Debug)]
struct Connections {
    /// Empty in memory, where the only connection does everything. Closed before the writer: the
    /// last connection to close merges the log into the file, which a read-only one cannot do.
    readers: Vec<Mutex<Connection>>,
    writer: Mutex<Connection>,
    /// How many times the file was replaced.
    generation: u64,
}

impl Connections {
    fn open(path: &Path) -> Result<Self, OpenError> {
        let mut writer = Connection::open(path)?;
        configure(&writer)?;
        if !schema::migrate(&mut writer)? {
            return Err(OpenError::Unusable("written by a newer version".to_owned()));
        }
        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let reader = Connection::open_with_flags(path, flags)?;
            configure(&reader)?;
            readers.push(Mutex::new(reader));
        }
        Ok(Self { readers, writer: Mutex::new(writer), generation: 0 })
    }

    fn in_memory() -> Result<Self, OpenError> {
        let mut writer = Connection::open_in_memory()?;
        configure(&writer)?;
        schema::migrate(&mut writer)?;
        Ok(Self { readers: Vec::new(), writer: Mutex::new(writer), generation: 0 })
    }

    fn reader(&self) -> MutexGuard<'_, Connection> {
        self.readers
            .iter()
            .find_map(Mutex::try_lock)
            .unwrap_or_else(|| self.readers.first().unwrap_or(&self.writer).lock())
    }
}

fn configure(connection: &Connection) -> rusqlite::Result<()> {
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.set_prepared_statement_cache_capacity(CACHED_STATEMENTS);
    // With a write-ahead log, NORMAL can lose the last writes on a power cut but never damages
    // the file: the right price for a cache.
    connection.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
    )
}

enum OpenError {
    /// The content is at fault: only another file will do.
    Unusable(String),
    /// The system is at fault (disk full, permissions…): the file may be fine, keep it.
    Failed(rusqlite::Error),
}

impl From<rusqlite::Error> for OpenError {
    fn from(error: rusqlite::Error) -> Self {
        // `Unknown` is how SQL errors are reported. Ours is valid, so the schema of the file is
        // not the one its version announces.
        if is_damage(&error) || code(&error) == Some(ErrorCode::Unknown) {
            Self::Unusable(error.to_string())
        } else {
            Self::Failed(error)
        }
    }
}

impl From<OpenError> for PortError {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Unusable(reason) => failure(&reason),
            OpenError::Failed(error) => failure(&error),
        }
    }
}

fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(code(error), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
}

fn code(error: &rusqlite::Error) -> Option<ErrorCode> {
    match error {
        rusqlite::Error::SqliteFailure(error, _) | rusqlite::Error::SqlInputError { error, .. } => {
            Some(error.code)
        }
        _ => None,
    }
}

pub fn failure(error: &impl Display) -> PortError {
    PortError::Storage(error.to_string())
}

fn warn_replaced(reason: &str) {
    log::warn!(
        "unusable database replaced by an empty one, saved settings and queue are lost: {reason}"
    );
}

/// Deletes a database and what SQLite keeps next to it. The database goes last: if this is
/// interrupted, no log is left behind that could be applied to the next file.
fn delete_files(path: &Path) -> io::Result<()> {
    for suffix in ["-wal", "-shm", "-journal", ""] {
        let mut file = OsString::from(path);
        file.push(suffix);
        match fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::ffi;
    use tempfile::TempDir;

    use super::*;

    fn store(directory: &TempDir) -> Store {
        Store::open(&directory.path().join("sillon.db")).unwrap()
    }

    fn save(store: &Store) {
        let row = "INSERT INTO state (key, value) VALUES ('a', 'b')";
        store.write(|transaction| transaction.execute(row, [])).unwrap();
    }

    fn count(store: &Store) -> PortResult<i64> {
        store.read(|transaction| {
            transaction.query_row("SELECT count(*) FROM state", [], |row| row.get(0))
        })
    }

    // Operations are nested here to overlap for sure: one that waited for another would hang.

    #[test]
    fn a_read_does_not_wait_for_the_write_in_progress() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);
        let during = store
            .write(|transaction| {
                transaction.execute("INSERT INTO state (key, value) VALUES ('a', 'b')", [])?;
                Ok(count(&store))
            })
            .unwrap();
        assert_eq!((during, count(&store)), (Ok(0), Ok(1)));
    }

    #[test]
    fn as_many_reads_as_readers_run_at_the_same_time() {
        fn nested(store: &Store, depth: usize) -> PortResult<i64> {
            if depth == 1 { count(store) } else { store.read(|_| Ok(nested(store, depth - 1)))? }
        }
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(nested(&store(&directory), READERS), Ok(0));
    }

    #[test]
    fn the_same_damage_reported_twice_replaces_the_file_once() {
        let directory = tempfile::tempdir().unwrap();
        let store = store(&directory);
        let damage = rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_CORRUPT), None);
        save(&store);
        store.start_afresh(0, &damage).unwrap();
        assert_eq!(count(&store), Ok(0));
        save(&store);
        store.start_afresh(0, &damage).unwrap();
        assert_eq!(count(&store), Ok(1), "written since the replacement");
        store.start_afresh(1, &damage).unwrap();
        assert_eq!(count(&store), Ok(0), "damaged again");
    }
}
