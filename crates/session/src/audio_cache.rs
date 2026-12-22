use std::{fmt, fs, io, path::PathBuf};

use librespot_core::cache::Cache;
use parking_lot::Mutex;
use sillon_application::ports::{PortError, PortResult};

use crate::error::storage_error;

/// Files already heard, encrypted and without their keys, in a directory owned by this type.
pub struct AudioCache {
    directory: PathBuf,
    limit: Mutex<u64>,
    current: Mutex<Cache>,
}

impl fmt::Debug for AudioCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioCache").field("directory", &self.directory).finish_non_exhaustive()
    }
}

impl AudioCache {
    /// Creates the directory if needed. Beyond `limit` bytes, the least recently played files are
    /// removed.
    pub fn open(directory: PathBuf, limit: u64) -> PortResult<Self> {
        let current = Mutex::new(open(&directory, limit)?);
        Ok(Self { directory, limit: Mutex::new(limit), current })
    }

    /// Frees the space in excess at once. The session already open keeps the previous limit until
    /// it closes.
    pub fn set_limit(&self, limit: u64) -> PortResult<()> {
        if *self.limit.lock() == limit {
            return Ok(());
        }
        *self.current.lock() = open(&self.directory, limit)?;
        *self.limit.lock() = limit;
        Ok(())
    }

    /// Removes every file. What is playing goes on: its file disappears once closed.
    pub fn clear(&self) -> PortResult<()> {
        match fs::remove_dir_all(self.files()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(storage_error(&error));
            }
            _ => {}
        }
        *self.current.lock() = open(&self.directory, *self.limit.lock())?;
        Ok(())
    }

    fn files(&self) -> PathBuf {
        self.directory.join("files")
    }

    /// Where downloads in progress go.
    pub(crate) fn partial(&self) -> PathBuf {
        self.directory.join("partial")
    }

    pub(crate) fn current(&self) -> Cache {
        self.current.lock().clone()
    }
}

fn open(directory: &std::path::Path, limit: u64) -> PortResult<Cache> {
    // No credentials path: librespot must never write them to a file.
    Cache::new(None, None, Some(directory.join("files")), Some(limit))
        .map_err(|error| PortError::Storage(error.kind.to_string()))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn with_files(sizes: &[usize]) -> (TempDir, AudioCache) {
        let directory = TempDir::new().unwrap();
        let files = directory.path().join("files/ab");
        fs::create_dir_all(&files).unwrap();
        for (index, size) in sizes.iter().enumerate() {
            fs::write(files.join(index.to_string()), vec![0; *size]).unwrap();
        }
        let cache = AudioCache::open(directory.path().to_owned(), 1_000).unwrap();
        (directory, cache)
    }

    fn left(directory: &TempDir) -> usize {
        fs::read_dir(directory.path().join("files/ab")).map_or(0, Iterator::count)
    }

    #[test]
    fn a_smaller_limit_frees_the_space_at_once() {
        let (directory, cache) = with_files(&[300, 300, 300]);
        assert_eq!(left(&directory), 3);
        cache.set_limit(400).unwrap();
        assert_eq!(left(&directory), 1);
    }

    #[test]
    fn clearing_leaves_a_cache_that_still_works() {
        let (directory, cache) = with_files(&[300]);
        cache.clear().unwrap();
        assert_eq!(left(&directory), 0);
        assert!(directory.path().join("files").is_dir());
        cache.clear().unwrap();
    }

    #[test]
    fn a_directory_that_cannot_be_created_is_an_error() {
        let directory = TempDir::new().unwrap();
        let file = directory.path().join("file");
        fs::write(&file, "").unwrap();
        assert!(matches!(AudioCache::open(file, 1), Err(PortError::Storage(_))));
    }
}
