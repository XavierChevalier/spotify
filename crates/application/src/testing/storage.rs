//! In-memory storage. Everything survives as long as the value does, and can fail on demand.

use std::{collections::HashMap, sync::Arc};

use parking_lot::Mutex;
use sillon_domain::{Album, Artist, MediaUri, Playlist, Track, match_quality, normalize};

use crate::ports::{
    LibraryCache, PageCache, PortError, PortResult, SearchResults, Secret, SecretStore, StateStore,
};

/// Text by key, with a switch that makes every access fail.
#[derive(Debug)]
struct Shelf<T> {
    values: Mutex<HashMap<String, T>>,
    failure: Mutex<Option<PortError>>,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self { values: Mutex::default(), failure: Mutex::default() }
    }
}

impl<T: Clone> Shelf<T> {
    fn check(&self) -> PortResult<()> {
        self.failure.lock().clone().map_or(Ok(()), Err)
    }

    fn load(&self, key: &str) -> PortResult<Option<T>> {
        self.check()?;
        Ok(self.values.lock().get(key).cloned())
    }

    fn save(&self, key: &str, value: T) -> PortResult<()> {
        self.check()?;
        self.values.lock().insert(key.to_owned(), value);
        Ok(())
    }

    fn delete(&self, key: &str) -> PortResult<()> {
        self.check()?;
        self.values.lock().remove(key);
        Ok(())
    }

    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<_> = self.values.lock().keys().cloned().collect();
        keys.sort_unstable();
        keys
    }
}

/// A [`StateStore`] that lives as long as the test.
#[derive(Debug, Default)]
pub struct MemoryState(Shelf<String>);

impl MemoryState {
    /// Every later access fails with `error`; `None` repairs the store.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.0.failure.lock() = error;
    }

    /// Sorted keys of what is stored.
    pub fn keys(&self) -> Vec<String> {
        self.0.keys()
    }
}

impl StateStore for MemoryState {
    fn load(&self, key: &str) -> PortResult<Option<String>> {
        self.0.load(key)
    }

    fn save(&self, key: &str, value: &str) -> PortResult<()> {
        self.0.save(key, value.to_owned())
    }

    fn delete(&self, key: &str) -> PortResult<()> {
        self.0.delete(key)
    }
}

/// A [`SecretStore`] that lives as long as the test.
#[derive(Debug, Default)]
pub struct MemorySecrets(Shelf<Secret>);

impl MemorySecrets {
    /// Every later access fails with `error`; `None` repairs the store.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.0.failure.lock() = error;
    }

    pub fn is_empty(&self) -> bool {
        self.0.values.lock().is_empty()
    }

    /// Whether some entry holds exactly `value`.
    pub fn holds(&self, value: &str) -> bool {
        self.0.values.lock().values().any(|secret| secret.expose() == value)
    }
}

impl SecretStore for MemorySecrets {
    fn load(&self, key: &str) -> PortResult<Option<Secret>> {
        self.0.load(key)
    }

    fn save(&self, key: &str, value: &Secret) -> PortResult<()> {
        self.0.save(key, value.clone())
    }

    fn delete(&self, key: &str) -> PortResult<()> {
        self.0.delete(key)
    }
}

/// A [`PageCache`] without a size limit.
#[derive(Debug, Default)]
pub struct MemoryPageCache(Shelf<(String, u64)>);

impl MemoryPageCache {
    /// Every later access fails with `error`; `None` repairs the cache.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.0.failure.lock() = error;
    }

    /// Sorted keys of what is stored.
    pub fn keys(&self) -> Vec<String> {
        self.0.keys()
    }
}

impl PageCache for MemoryPageCache {
    fn get(&self, key: &str, now_ms: u64) -> PortResult<Option<(String, u64)>> {
        let entry = self.0.load(key)?;
        Ok(entry.map(|(value, saved_ms)| (value, now_ms.saturating_sub(saved_ms))))
    }

    fn put(&self, key: &str, value: &str, now_ms: u64) -> PortResult<()> {
        self.0.save(key, (value.to_owned(), now_ms))
    }

    fn clear(&self) -> PortResult<()> {
        self.0.check()?;
        self.0.values.lock().clear();
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Listings {
    tracks: Vec<Track>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    playlists: Vec<Playlist>,
}

/// A [`LibraryCache`] that behaves like the real one, ordering and search included.
#[derive(Debug, Default)]
pub struct MemoryLibraryCache {
    listings: Mutex<Listings>,
    failure: Mutex<Option<PortError>>,
}

impl MemoryLibraryCache {
    /// Every later access fails with `error`; `None` repairs the cache.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.failure.lock() = error;
    }

    pub fn is_empty(&self) -> bool {
        let listings = self.listings.lock();
        listings.tracks.is_empty()
            && listings.albums.is_empty()
            && listings.artists.is_empty()
            && listings.playlists.is_empty()
    }

    fn access<R>(&self, work: impl FnOnce(&mut Listings) -> R) -> PortResult<R> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(error);
        }
        Ok(work(&mut self.listings.lock()))
    }
}

fn put_first<T: Clone>(items: &mut Vec<T>, item: &T, same: impl Fn(&T) -> bool) {
    items.retain(|other| !same(other));
    items.insert(0, item.clone());
}

/// Items whose text matches, best first; equal matches keep the listing order.
fn ranked<T: Clone>(
    items: &[T],
    query: &str,
    limit: usize,
    text: impl Fn(&T) -> (Arc<str>, String),
) -> Vec<T> {
    let mut found: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let (name, everything) = text(item);
            let by_name = match_quality(query, &normalize(&name));
            let quality = by_name.or_else(|| match_quality(query, &normalize(&everything)))?;
            Some((by_name.is_some(), quality, item))
        })
        .collect();
    found.sort_by_key(|(by_name, quality, _)| std::cmp::Reverse((*by_name, *quality)));
    found.into_iter().take(limit).map(|(_, _, item)| item.clone()).collect()
}

impl LibraryCache for MemoryLibraryCache {
    fn liked_tracks(&self) -> PortResult<Vec<Track>> {
        self.access(|all| all.tracks.clone())
    }

    fn albums(&self) -> PortResult<Vec<Album>> {
        self.access(|all| all.albums.clone())
    }

    fn artists(&self) -> PortResult<Vec<Artist>> {
        self.access(|all| all.artists.clone())
    }

    fn playlists(&self) -> PortResult<Vec<Playlist>> {
        self.access(|all| all.playlists.clone())
    }

    fn replace_liked_tracks(&self, tracks: &[Track]) -> PortResult<()> {
        self.access(|all| all.tracks = tracks.to_vec())
    }

    fn replace_albums(&self, albums: &[Album]) -> PortResult<()> {
        self.access(|all| all.albums = albums.to_vec())
    }

    fn replace_artists(&self, artists: &[Artist]) -> PortResult<()> {
        self.access(|all| all.artists = artists.to_vec())
    }

    fn replace_playlists(&self, playlists: &[Playlist]) -> PortResult<()> {
        self.access(|all| all.playlists = playlists.to_vec())
    }

    fn put_track(&self, track: &Track) -> PortResult<()> {
        self.access(|all| put_first(&mut all.tracks, track, |other| other.id == track.id))
    }

    fn put_album(&self, album: &Album) -> PortResult<()> {
        self.access(|all| put_first(&mut all.albums, album, |other| other.id == album.id))
    }

    fn put_artist(&self, artist: &Artist) -> PortResult<()> {
        self.access(|all| put_first(&mut all.artists, artist, |other| other.id == artist.id))
    }

    fn put_playlist(&self, playlist: &Playlist) -> PortResult<()> {
        self.access(|all| put_first(&mut all.playlists, playlist, |other| other.id == playlist.id))
    }

    fn remove(&self, uri: &MediaUri) -> PortResult<()> {
        self.access(|all| match uri {
            MediaUri::Track(id) => all.tracks.retain(|track| track.id != *id),
            MediaUri::Album(id) => all.albums.retain(|album| album.id != *id),
            MediaUri::Artist(id) => all.artists.retain(|artist| artist.id != *id),
            MediaUri::Playlist(id) => all.playlists.retain(|playlist| playlist.id != *id),
        })
    }

    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>> {
        self.access(|all| {
            uris.iter()
                .map(|uri| match uri {
                    MediaUri::Track(id) => all.tracks.iter().any(|track| track.id == *id),
                    MediaUri::Album(id) => all.albums.iter().any(|album| album.id == *id),
                    MediaUri::Artist(id) => all.artists.iter().any(|artist| artist.id == *id),
                    MediaUri::Playlist(id) => all.playlists.iter().any(|list| list.id == *id),
                })
                .collect()
        })
    }

    fn search(&self, query: &str, limit: usize) -> PortResult<SearchResults> {
        let query = normalize(query);
        self.access(|all| SearchResults {
            tracks: ranked(&all.tracks, &query, limit, |track| {
                (Arc::clone(&track.title), format!("{} {}", track.title, track.artist_line()))
            }),
            artists: ranked(&all.artists, &query, limit, |artist| {
                (Arc::clone(&artist.name), String::new())
            }),
            albums: ranked(&all.albums, &query, limit, |album| {
                (Arc::clone(&album.title), format!("{} {}", album.title, album.artist_line()))
            }),
            playlists: ranked(&all.playlists, &query, limit, |playlist| {
                (Arc::clone(&playlist.name), String::new())
            }),
        })
    }

    fn clear(&self) -> PortResult<()> {
        self.access(|all| *all = Listings::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sample;

    #[test]
    fn put_inserts_at_the_top_or_moves_there() {
        let cache = MemoryLibraryCache::default();
        for id in ["a", "b", "a"] {
            cache.put_track(&sample::track(id)).unwrap();
        }
        assert_eq!(cache.liked_tracks().unwrap(), sample::tracks("a b"));
    }

    #[test]
    fn search_puts_name_matches_before_the_others() {
        let cache = MemoryLibraryCache::default();
        let mut by_artist = sample::track("a");
        by_artist.artists[0].name = "Éveil".into();
        let mut by_title = sample::track("b");
        by_title.title = "Le bel éveil".into();
        cache.replace_liked_tracks(&[by_artist.clone(), by_title.clone()]).unwrap();
        assert_eq!(cache.search("EVEIL", 5).unwrap().tracks, [by_title.clone(), by_artist]);
        assert_eq!(cache.search("eveil", 1).unwrap().tracks, [by_title]);
    }

    #[test]
    fn pages_tell_their_age() {
        let pages = MemoryPageCache::default();
        pages.put("k", "v", 1_000).unwrap();
        assert_eq!(pages.get("k", 1_500).unwrap(), Some(("v".into(), 500)));
        assert_eq!(pages.get("other", 1_500).unwrap(), None);
    }

    #[test]
    fn stores_fail_on_demand_and_recover() {
        let state = MemoryState::default();
        let full = PortError::Storage("disk full".into());
        state.fail_with(Some(full.clone()));
        assert_eq!(state.save("k", "v"), Err(full));
        state.fail_with(None);
        assert_eq!(state.load("k"), Ok(None));
    }
}
