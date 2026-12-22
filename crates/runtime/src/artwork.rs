//! Artwork files: a bounded cache on disk in front of the network.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use sillon_application::ports::{ArtworkFiles, ArtworkSource, JobRunner};

/// No cover is this large: protects the disk and the memory from a wrong answer.
const MAX_IMAGE_BYTES: u64 = 8 << 20;
const TIMEOUT: Duration = Duration::from_secs(15);

/// Downloads one image.
pub trait Download: Send + Sync {
    fn get(&self, url: &str) -> Option<Vec<u8>>;
}

/// HTTPS only, without cookies nor credentials.
#[derive(Debug)]
pub struct HttpsDownload(ureq::Agent);

impl HttpsDownload {
    pub fn new() -> Self {
        Self(
            ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(2)
                .timeout_global(Some(TIMEOUT))
                .build()
                .into(),
        )
    }
}

impl Default for HttpsDownload {
    fn default() -> Self {
        Self::new()
    }
}

impl Download for HttpsDownload {
    fn get(&self, url: &str) -> Option<Vec<u8>> {
        let mut answer = self.0.get(url).call().ok()?;
        answer.body_mut().with_config().limit(MAX_IMAGE_BYTES).read_to_vec().ok()
    }
}

/// Files named after the hash of their address, the least recently used removed first.
struct Files {
    directory: PathBuf,
    capacity: u64,
    /// Size on disk. Counted at start-up, then kept up to date.
    size: Mutex<u64>,
}

impl Files {
    fn open(directory: PathBuf, capacity: u64) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let size = list(&directory).iter().map(|file| file.size).sum();
        let files = Self { directory, capacity, size: Mutex::new(size) };
        files.trim();
        Ok(files)
    }

    fn path(&self, url: &str) -> PathBuf {
        let mut name = String::with_capacity(64);
        for byte in Sha256::digest(url.as_bytes()) {
            name.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
            name.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
        }
        self.directory.join(name)
    }

    fn read(&self, url: &str) -> Option<Vec<u8>> {
        let path = self.path(url);
        let bytes = fs::read(&path).ok()?;
        // The date is the "last used" of the eviction. Losing one only evicts a file early.
        let _ = fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        Some(bytes)
    }

    fn write(&self, url: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(url);
        // Renamed once complete: a crash never leaves half an image under its final name.
        let partial = path.with_extension("part");
        fs::write(&partial, bytes)?;
        let replaced = fs::metadata(&path).map_or(0, |file| file.len());
        fs::rename(&partial, &path)?;
        let mut size = self.size.lock();
        *size = (*size + bytes.len() as u64).saturating_sub(replaced);
        let full = *size > self.capacity;
        drop(size);
        if full {
            self.trim();
        }
        Ok(())
    }

    /// Down to 90 %, so that a full cache is not listed again at each new image.
    fn trim(&self) {
        let mut size = self.size.lock();
        if *size <= self.capacity {
            return;
        }
        let mut files = list(&self.directory);
        files.sort_by_key(|file| file.used);
        *size = files.iter().map(|file| file.size).sum();
        for file in files {
            if *size <= self.capacity / 10 * 9 {
                break;
            }
            if fs::remove_file(&file.path).is_ok() {
                *size = size.saturating_sub(file.size);
            }
        }
    }

    fn clear(&self) {
        let mut size = self.size.lock();
        for file in list(&self.directory) {
            let _ = fs::remove_file(file.path);
        }
        *size = 0;
    }
}

struct Stored {
    path: PathBuf,
    size: u64,
    used: SystemTime,
}

fn list(directory: &Path) -> Vec<Stored> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| Stored {
                path: entry.path(),
                size: metadata.len(),
                used: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect()
}

/// Answers from the disk, else from the network, on the given workers.
pub struct ArtworkCache {
    files: Arc<Files>,
    download: Arc<dyn Download>,
    workers: Arc<dyn JobRunner>,
}

impl fmt::Debug for ArtworkCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArtworkCache")
            .field("directory", &self.files.directory)
            .finish_non_exhaustive()
    }
}

impl ArtworkCache {
    pub fn open(
        directory: PathBuf,
        capacity: u64,
        download: Arc<dyn Download>,
        workers: Arc<dyn JobRunner>,
    ) -> io::Result<Self> {
        Ok(Self { files: Arc::new(Files::open(directory, capacity)?), download, workers })
    }

    pub fn clear(&self) {
        self.files.clear();
    }
}

impl ArtworkSource for ArtworkCache {
    fn request(&self, url: &str, done: Box<dyn FnOnce(Option<Vec<u8>>) + Send>) {
        let (files, download, url) = (self.files.clone(), self.download.clone(), url.to_owned());
        self.workers.run(Box::new(move || {
            let bytes = files.read(&url).or_else(|| {
                let bytes = download.get(&url)?;
                if let Err(error) = files.write(&url, &bytes) {
                    log::warn!("an artwork could not be kept: {error}");
                }
                Some(bytes)
            });
            done(bytes);
        }));
    }
}

impl ArtworkFiles for ArtworkCache {
    fn path(&self, url: &str) -> Option<PathBuf> {
        let path = self.files.path(url);
        path.is_file().then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use sillon_application::testing::InlineJobs;
    use tempfile::TempDir;

    use super::*;

    /// Serves images of 100 bytes and counts the downloads. Fails for addresses with "missing".
    #[derive(Default)]
    struct FakeNetwork {
        asked: Mutex<Vec<String>>,
    }

    impl Download for FakeNetwork {
        fn get(&self, url: &str) -> Option<Vec<u8>> {
            self.asked.lock().push(url.to_owned());
            (!url.contains("missing")).then(|| vec![url.len() as u8; 100])
        }
    }

    struct Fixture {
        directory: TempDir,
        network: Arc<FakeNetwork>,
    }

    impl Fixture {
        fn new() -> Self {
            Self { directory: TempDir::new().expect("a directory"), network: Arc::default() }
        }

        fn cache(&self, capacity: u64) -> ArtworkCache {
            ArtworkCache::open(
                self.directory.path().join("artwork"),
                capacity,
                self.network.clone(),
                Arc::new(InlineJobs),
            )
            .expect("a writable directory")
        }

        fn downloads(&self) -> usize {
            self.network.asked.lock().len()
        }
    }

    fn get(cache: &ArtworkCache, url: &str) -> Option<Vec<u8>> {
        let answer = Arc::new(Mutex::new(None));
        let slot = answer.clone();
        cache.request(url, Box::new(move |bytes| *slot.lock() = Some(bytes)));
        let answer = answer.lock().take();
        answer.expect("InlineJobs answers before returning")
    }

    fn age(cache: &ArtworkCache, url: &str, seconds: u64) {
        let file = fs::File::options().append(true).open(cache.files.path(url)).expect("a file");
        file.set_modified(SystemTime::now() - Duration::from_secs(seconds)).expect("a date");
    }

    #[test]
    fn an_image_is_downloaded_once_even_across_restarts() {
        let fixture = Fixture::new();
        let first = get(&fixture.cache(1_000), "https://covers.test/a");
        let second = get(&fixture.cache(1_000), "https://covers.test/a");
        assert_eq!(first, second);
        assert_eq!(fixture.downloads(), 1);
    }

    #[test]
    fn a_failure_is_reported_and_not_remembered() {
        let fixture = Fixture::new();
        let cache = fixture.cache(1_000);
        assert_eq!(get(&cache, "https://covers.test/missing"), None);
        assert_eq!(get(&cache, "https://covers.test/missing"), None);
        assert_eq!(fixture.downloads(), 2, "tried again");
        assert_eq!(cache.path("https://covers.test/missing"), None);
    }

    #[test]
    fn the_least_recently_used_images_leave_when_the_cache_is_full() {
        let fixture = Fixture::new();
        let cache = fixture.cache(300);
        for (url, age_in_seconds) in [("a", 30), ("b", 20), ("c", 10)] {
            get(&cache, url);
            age(&cache, url, age_in_seconds);
        }
        get(&cache, "a"); // Used again: now more recent than b and c.
        get(&cache, "d");

        assert!(cache.path("a").is_some() && cache.path("d").is_some());
        assert!(cache.path("b").is_none());
        assert!(list(&cache.files.directory).iter().map(|file| file.size).sum::<u64>() <= 300);
    }

    #[test]
    fn a_smaller_limit_applies_when_the_cache_is_opened_again() {
        let fixture = Fixture::new();
        let cache = fixture.cache(1_000);
        for url in ["a", "b", "c", "d"] {
            get(&cache, url);
        }
        let smaller = fixture.cache(200);
        assert!(list(&smaller.files.directory).len() <= 2);
    }

    #[test]
    fn the_file_of_an_image_is_known_once_it_is_on_the_device() {
        let fixture = Fixture::new();
        let cache = fixture.cache(1_000);
        assert_eq!(cache.path("https://covers.test/../../etc"), None);
        get(&cache, "https://covers.test/../../etc");
        let path = cache.path("https://covers.test/../../etc").expect("downloaded");
        assert_eq!(path.parent(), Some(cache.files.directory.as_path()), "never outside");
    }

    #[test]
    fn clearing_removes_everything() {
        let fixture = Fixture::new();
        let cache = fixture.cache(1_000);
        get(&cache, "a");
        cache.clear();
        assert_eq!(cache.path("a"), None);
        get(&cache, "a");
        assert_eq!(fixture.downloads(), 2);
    }
}
