//! A simulated catalog: albums, artists, playlists, lyrics and search.

use std::{collections::HashMap, sync::Arc};

use parking_lot::Mutex;
use sillon_domain::{
    AlbumId, Artist, ArtistId, Lyrics, PlaylistId, Track, TrackId, match_quality, normalize,
};

use super::library::Script;
use crate::{
    library::HiddenPlaylists,
    ports::{
        AlbumDetail, ArtistDetail, ArtistInsights, Catalog, LyricsProvider, PlaylistDetail,
        PortError, PortResult, SearchPage, SearchResults,
    },
};

/// Requests the simulated catalog answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CatalogCall {
    Search,
    Track,
    Album,
    Artist,
    Playlist,
    Lyrics,
    PopularTracks,
    RelatedArtists,
    HiddenPlaylist,
}

/// Same limit as the real service.
const SEARCH_PAGE: usize = 10;

#[derive(Debug, Default)]
struct Content {
    everything: SearchResults,
    albums: HashMap<AlbumId, AlbumDetail>,
    artists: HashMap<ArtistId, ArtistDetail>,
    playlists: HashMap<PlaylistId, PlaylistDetail>,
    hidden_playlists: HashMap<PlaylistId, Vec<Track>>,
    lyrics: HashMap<TrackId, Arc<Lyrics>>,
    popular_tracks: HashMap<ArtistId, Vec<Track>>,
    related_artists: HashMap<ArtistId, Vec<Artist>>,
    answers: HashMap<String, SearchResults>,
}

/// Everything the service publishes. What was not added is not found.
///
/// Artist insights are unsupported for artists without any, as when in-app playback is off.
#[derive(Debug, Default)]
pub struct FakeCatalog {
    content: Mutex<Content>,
    pub script: Script<CatalogCall>,
}

impl FakeCatalog {
    pub fn add_track(&self, track: Track) {
        self.content.lock().everything.tracks.push(track);
    }

    /// Adds an album, or replaces it.
    pub fn add_album(&self, detail: AlbumDetail) {
        let content = &mut *self.content.lock();
        content.everything.albums.retain(|album| album.id != detail.album.id);
        content.everything.albums.push(detail.album.clone());
        content.albums.insert(detail.album.id.clone(), detail);
    }

    /// Adds an artist, or replaces it.
    pub fn add_artist(&self, detail: ArtistDetail) {
        let content = &mut *self.content.lock();
        content.everything.artists.retain(|artist| artist.id != detail.artist.id);
        content.everything.artists.push(detail.artist.clone());
        content.artists.insert(detail.artist.id.clone(), detail);
    }

    /// Adds a playlist, or replaces it.
    pub fn add_playlist(&self, detail: PlaylistDetail) {
        let content = &mut *self.content.lock();
        content.everything.playlists.retain(|playlist| playlist.id != detail.playlist.id);
        content.everything.playlists.push(detail.playlist.clone());
        content.playlists.insert(detail.playlist.id.clone(), detail);
    }

    /// Tracks only the second provider can read.
    pub fn add_hidden_playlist(&self, id: PlaylistId, tracks: Vec<Track>) {
        self.content.lock().hidden_playlists.insert(id, tracks);
    }

    pub fn add_lyrics(&self, id: TrackId, lyrics: Lyrics) {
        self.content.lock().lyrics.insert(id, Arc::new(lyrics));
    }

    pub fn add_insights(&self, id: ArtistId, popular: Vec<Track>, related: Vec<Artist>) {
        let content = &mut *self.content.lock();
        content.popular_tracks.insert(id.clone(), popular);
        content.related_artists.insert(id, related);
    }

    /// Fixes the complete answer to one query. Others are answered from the published names.
    pub fn answer_search(&self, query: &str, results: SearchResults) {
        self.content.lock().answers.insert(normalize(query), results);
    }
}

fn found<K, V: Clone>(map: &HashMap<K, V>, key: &K) -> PortResult<V>
where
    K: Eq + std::hash::Hash,
{
    map.get(key).cloned().ok_or(PortError::NotFound)
}

fn page<T: Clone>(items: &[T], page: SearchPage, matches: impl Fn(&T) -> bool) -> Vec<T> {
    let skipped = usize::from(page.0) * SEARCH_PAGE;
    items.iter().filter(|item| matches(item)).skip(skipped).take(SEARCH_PAGE).cloned().collect()
}

impl Catalog for FakeCatalog {
    fn search(&self, query: &str, at: SearchPage) -> PortResult<SearchResults> {
        self.script.play(CatalogCall::Search, || {
            let query = normalize(query);
            let content = self.content.lock();
            let fixed = content.answers.get(&query);
            let results = fixed.unwrap_or(&content.everything);
            let matches =
                |text: &str| fixed.is_some() || match_quality(&query, &normalize(text)).is_some();
            Ok(SearchResults {
                tracks: page(&results.tracks, at, |track| {
                    matches(&format!("{} {}", track.title, track.artist_line()))
                }),
                artists: page(&results.artists, at, |artist| matches(&artist.name)),
                albums: page(&results.albums, at, |album| matches(&album.title)),
                playlists: page(&results.playlists, at, |playlist| matches(&playlist.name)),
            })
        })
    }

    fn track(&self, id: &TrackId) -> PortResult<Track> {
        self.script.play(CatalogCall::Track, || {
            let content = self.content.lock();
            let track = content.everything.tracks.iter().find(|track| track.id == *id);
            track.cloned().ok_or(PortError::NotFound)
        })
    }

    fn album(&self, id: &AlbumId) -> PortResult<AlbumDetail> {
        self.script.play(CatalogCall::Album, || found(&self.content.lock().albums, id))
    }

    fn artist(&self, id: &ArtistId) -> PortResult<ArtistDetail> {
        self.script.play(CatalogCall::Artist, || found(&self.content.lock().artists, id))
    }

    fn playlist(&self, id: &PlaylistId) -> PortResult<PlaylistDetail> {
        self.script.play(CatalogCall::Playlist, || found(&self.content.lock().playlists, id))
    }
}

impl ArtistInsights for FakeCatalog {
    fn popular_tracks(&self, artist: &Artist) -> PortResult<Vec<Track>> {
        self.script.play(CatalogCall::PopularTracks, || {
            let popular = self.content.lock().popular_tracks.get(&artist.id).cloned();
            popular.ok_or(PortError::Unsupported)
        })
    }

    fn related_artists(&self, id: &ArtistId) -> PortResult<Vec<Artist>> {
        self.script.play(CatalogCall::RelatedArtists, || {
            let related = self.content.lock().related_artists.get(id).cloned();
            related.ok_or(PortError::Unsupported)
        })
    }
}

impl LyricsProvider for FakeCatalog {
    fn lyrics(&self, id: &TrackId) -> PortResult<Option<Arc<Lyrics>>> {
        self.script.play(CatalogCall::Lyrics, || Ok(self.content.lock().lyrics.get(id).cloned()))
    }
}

impl HiddenPlaylists for FakeCatalog {
    fn tracks(&self, id: &PlaylistId) -> PortResult<Vec<Track>> {
        self.script
            .play(CatalogCall::HiddenPlaylist, || found(&self.content.lock().hidden_playlists, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sample;

    #[test]
    fn search_pages_hold_ten_items_and_end() {
        let catalog = FakeCatalog::default();
        for i in 0..13 {
            catalog.add_track(sample::track(&i.to_string()));
        }
        assert_eq!(catalog.search("track", SearchPage(0)).unwrap().tracks.len(), 10);
        assert_eq!(catalog.search("track", SearchPage(1)).unwrap().tracks.len(), 3);
        assert!(catalog.search("track", SearchPage(2)).unwrap().is_empty());
        assert!(catalog.search("nothing like it", SearchPage(0)).unwrap().is_empty());
    }

    #[test]
    fn what_was_not_added_is_not_found() {
        let catalog = FakeCatalog::default();
        assert_eq!(catalog.album(&"a".into()), Err(PortError::NotFound));
        assert_eq!(catalog.lyrics(&"a".into()), Ok(None));
        assert_eq!(catalog.popular_tracks(&sample::artist("a")), Err(PortError::Unsupported));
    }
}
