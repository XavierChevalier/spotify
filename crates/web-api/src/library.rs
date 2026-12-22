use std::fmt::Write as _;

use sillon_application::ports::{
    Cursor, History, Page, PortError, PortResult, RemoteLibrary, TimeRange,
};
use sillon_domain::{Album, Artist, MediaUri, Playlist, Track, UserProfile};

use crate::{
    client::{ApiClient, PAGE_SIZE, Request},
    parse::{self, Listing},
};

/// The most the service accepts per request to `/me/library`.
const LIBRARY_BATCH: usize = 40;

const LIBRARY: [&str; 2] = ["me", "library"];

impl ApiClient {
    /// A page of a listing of the user, whose cursor is a position.
    fn library_page<T>(
        &self,
        listing: &Request,
        cursor: Option<&Cursor>,
        parse: impl FnOnce(&[u8]) -> PortResult<Listing<T>>,
    ) -> PortResult<Page<T>> {
        let offset = match cursor {
            None => 0,
            Some(Cursor(text)) => {
                text.parse().map_err(|_| PortError::Protocol("unknown cursor".into()))?
            }
        };
        let page = self.page(listing, offset, parse)?;
        Ok(Page {
            next: page.next_offset(offset).map(|offset| Cursor(offset.to_string())),
            total: page.total,
            items: page.entries.into_iter().flatten().collect(),
        })
    }

    fn change_library(&self, request: &Request, uris: &[MediaUri]) -> PortResult<()> {
        for batch in uris.chunks(LIBRARY_BATCH) {
            self.send(&request.clone().query("uris", joined(batch)))?;
        }
        Ok(())
    }
}

impl RemoteLibrary for ApiClient {
    fn profile(&self) -> PortResult<UserProfile> {
        self.read(&Request::get(["me"]), parse::profile)
    }

    fn liked_tracks(&self, cursor: Option<&Cursor>) -> PortResult<Page<Track>> {
        let listing = Request::get(["me", "tracks"]).for_my_market();
        self.library_page(&listing, cursor, parse::entries)
    }

    fn saved_albums(&self, cursor: Option<&Cursor>) -> PortResult<Page<Album>> {
        let listing = Request::get(["me", "albums"]).for_my_market();
        self.library_page(&listing, cursor, parse::saved_albums)
    }

    fn followed_artists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Artist>> {
        let mut request =
            Request::get(["me", "following"]).query("type", "artist").query("limit", PAGE_SIZE);
        if let Some(Cursor(after)) = cursor {
            request = request.query("after", after);
        }
        self.read(&request, parse::followed_artists)
    }

    fn playlists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Playlist>> {
        self.library_page(&Request::get(["me", "playlists"]), cursor, parse::playlists)
    }

    fn add(&self, uris: &[MediaUri]) -> PortResult<()> {
        self.change_library(&Request::put(LIBRARY), uris)
    }

    fn remove(&self, uris: &[MediaUri]) -> PortResult<()> {
        self.change_library(&Request::delete(LIBRARY), uris)
    }

    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>> {
        let mut answers = Vec::with_capacity(uris.len());
        for batch in uris.chunks(LIBRARY_BATCH) {
            let request = Request::get(["me", "library", "contains"]).query("uris", joined(batch));
            answers.extend(self.read(&request, |body| parse::flags(body, batch.len()))?);
        }
        Ok(answers)
    }
}

impl History for ApiClient {
    fn recently_played(&self) -> PortResult<Vec<Track>> {
        let request = Request::get(["me", "player", "recently-played"]).query("limit", PAGE_SIZE);
        Ok(self.read(&request, parse::entries)?.into_items())
    }

    fn top_tracks(&self, range: TimeRange) -> PortResult<Vec<Track>> {
        Ok(self.read(&top("tracks", range), parse::tracks)?.into_items())
    }

    fn top_artists(&self, range: TimeRange) -> PortResult<Vec<Artist>> {
        Ok(self.read(&top("artists", range), parse::artists)?.into_items())
    }
}

fn top(kind: &str, range: TimeRange) -> Request {
    let range = match range {
        TimeRange::Short => "short_term",
        TimeRange::Medium => "medium_term",
        TimeRange::Long => "long_term",
    };
    Request::get(["me", "top", kind]).query("time_range", range).query("limit", PAGE_SIZE)
}

fn joined(uris: &[MediaUri]) -> String {
    let mut text = String::new();
    for (i, uri) in uris.iter().enumerate() {
        let comma = if i > 0 { "," } else { "" };
        // Writing to a `String` cannot fail.
        let _ = write!(text, "{comma}{uri}");
    }
    text
}
