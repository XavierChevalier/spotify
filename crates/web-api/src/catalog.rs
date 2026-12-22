use std::collections::HashMap;

use sillon_application::ports::{
    AlbumDetail, ArtistDetail, Catalog, PlaylistDetail, PortError, PortResult, SearchPage,
    SearchResults,
};
use sillon_domain::{Album, AlbumId, ArtistId, PlaylistId, Track, TrackId, normalize};

use crate::{
    client::{ApiClient, Request},
    parse::{self, Release},
};

/// The most the service serves per kind and page.
const SEARCH_LIMIT: u32 = 10;
const LAST_SEARCH_OFFSET: u32 = 1000;

impl Catalog for ApiClient {
    fn search(&self, query: &str, page: SearchPage) -> PortResult<SearchResults> {
        let offset = u32::from(page.0) * SEARCH_LIMIT;
        if query.trim().is_empty() || offset > LAST_SEARCH_OFFSET {
            return Ok(SearchResults::default());
        }
        let request = Request::get(["search"])
            .query("q", query)
            .query("type", "track,artist,album,playlist")
            .for_my_market()
            .query("limit", SEARCH_LIMIT)
            .query("offset", offset);
        self.read(&request, parse::search)
    }

    fn track(&self, id: &TrackId) -> PortResult<Track> {
        self.read(&Request::get(["tracks", id.as_str()]).for_my_market(), parse::track)
    }

    fn album(&self, id: &AlbumId) -> PortResult<AlbumDetail> {
        let request = Request::get(["albums", id.as_str()]).for_my_market();
        let (album, first) = self.read(&request, parse::album)?;
        let reference = album.reference();
        let listing = Request::get(["albums", id.as_str(), "tracks"]).for_my_market();
        let mut tracks =
            self.whole(first, listing, |body| parse::album_tracks(body, &reference))?;
        tracks.sort_by_key(|track| (track.disc, track.number));
        Ok(AlbumDetail { album, tracks })
    }

    fn artist(&self, id: &ArtistId) -> PortResult<ArtistDetail> {
        let artist = self.read(&Request::get(["artists", id.as_str()]), parse::artist)?;
        let listing = Request::get(["artists", id.as_str(), "albums"])
            .query("include_groups", "album,single")
            .for_my_market();
        let releases = self.whole(None, listing, parse::releases)?;
        Ok(ArtistDetail { artist, albums: discography(releases) })
    }

    fn playlist(&self, id: &PlaylistId) -> PortResult<PlaylistDetail> {
        let request = Request::get(["playlists", id.as_str()]).for_my_market();
        let (playlist, first) = self.read(&request, parse::playlist)?;
        let Some(first) = first else {
            return Ok(PlaylistDetail { playlist, tracks: None });
        };
        match self.whole(Some(first), playlist_content(id), parse::entries) {
            Ok(tracks) => Ok(PlaylistDetail { playlist, tracks: Some(tracks) }),
            // The other way the service hides the content of other people's playlists.
            Err(PortError::Forbidden | PortError::NotFound) => {
                Ok(PlaylistDetail { playlist, tracks: None })
            }
            Err(error) => Err(error),
        }
    }
}

pub(crate) fn playlist_content(id: &PlaylistId) -> Request {
    Request::get(["playlists", id.as_str(), "items"]).for_my_market()
}

/// Newest first. The service lists the same album once per edition (explicit, regional…): only
/// the most complete one with a given title and year is kept.
fn discography(mut releases: Vec<Release>) -> Vec<Album> {
    releases.sort_by(|a, b| b.date.cmp(&a.date));
    let mut albums: Vec<Album> = Vec::with_capacity(releases.len());
    let mut places = HashMap::new();
    for Release { album, .. } in releases {
        let mut title = normalize(&album.title);
        if title.is_empty() {
            title = album.title.to_string();
        }
        let place = *places.entry((title, album.release_year)).or_insert(albums.len());
        match albums.get_mut(place) {
            Some(kept) if album.total_tracks > kept.total_tracks => *kept = album,
            Some(_) => {}
            None => albums.push(album),
        }
    }
    albums
}
