//! The search tab.

use std::{sync::Arc, time::Duration};

use sillon_application::{
    library::{MediaItem, SearchStatus, SearchView as Found},
    ports::SearchResults,
};
use sillon_domain::{MediaUri, Track, normalize};

use crate::{
    BusyState, Card, SearchFilter, SearchView, TrackRow,
    describe::{album_card, artist_card, item_card, playlist_card},
};

/// Pause in typing after which the service is asked. Shorter than the time to notice it, long
/// enough to skip most of the letters.
const TYPING_PAUSE: Duration = Duration::from_millis(200);
/// Items of each kind on the overview. The filters show them all.
const OVERVIEW_TRACKS: usize = 5;
const OVERVIEW_CARDS: usize = 3;

#[derive(Debug, Default)]
pub struct SearchTab {
    query: Arc<str>,
    pub filter: SearchFilter,
    pub recent: Vec<Arc<str>>,
    found: Option<Found>,
    /// When to send the query, on the monotonic clock.
    due: Option<Duration>,
}

impl SearchTab {
    pub fn type_query(&mut self, text: &str, now: Duration) {
        self.query = text.into();
        self.due = Some(now + TYPING_PAUSE);
        if self.is_blank() {
            self.found = None;
        }
    }

    pub const fn due(&self) -> Option<Duration> {
        self.due
    }

    /// The query to send now, if it is time to.
    pub fn take_due(&mut self, now: Duration) -> Option<Arc<str>> {
        self.due.filter(|due| *due <= now)?;
        self.due = None;
        Some(Arc::clone(&self.query))
    }

    /// The query, to send without waiting.
    pub fn submit(&mut self) -> Arc<str> {
        self.due = None;
        Arc::clone(&self.query)
    }

    /// Nothing to search for: the recent searches show instead.
    pub fn is_blank(&self) -> bool {
        normalize(&self.query).is_empty()
    }

    pub fn received(&mut self, found: Found) {
        // An answer may cross the key that erased the query.
        if !self.is_blank() {
            self.found = Some(found);
        }
    }

    pub fn has_failed(&self) -> bool {
        matches!(self.found, Some(Found { status: SearchStatus::Failed(_), .. }))
    }

    /// The track of a row, as displayed.
    pub fn track(&self, row: usize) -> Option<&Track> {
        self.tracks().get(row)
    }

    pub fn tracks(&self) -> &[Track] {
        let tracks = self.results().map_or(&[][..], |results| &results.tracks);
        match self.filter {
            SearchFilter::All => &tracks[..tracks.len().min(OVERVIEW_TRACKS)],
            SearchFilter::Tracks => tracks,
            _ => &[],
        }
    }

    pub fn find(&self, uri: &MediaUri) -> Option<MediaItem> {
        let results = self.results()?;
        let best = self.found.as_ref().and_then(|found| found.best.clone());
        best.filter(|best| best.uri() == *uri).or_else(|| find_in(results, uri))
    }

    fn results(&self) -> Option<&SearchResults> {
        self.found.as_ref().map(|found| &found.results)
    }

    fn cards(&self) -> Vec<Card> {
        let Some(results) = self.results() else { return Vec::new() };
        let artists = results.artists.iter().map(artist_card);
        let albums = results.albums.iter().map(album_card);
        let playlists = results.playlists.iter().map(playlist_card);
        match self.filter {
            SearchFilter::All => artists
                .take(OVERVIEW_CARDS)
                .chain(albums.take(OVERVIEW_CARDS))
                .chain(playlists.take(OVERVIEW_CARDS))
                .collect(),
            SearchFilter::Tracks => Vec::new(),
            SearchFilter::Artists => artists.collect(),
            SearchFilter::Albums => albums.collect(),
            SearchFilter::Playlists => playlists.collect(),
        }
    }

    pub fn view(&self, tracks: Vec<TrackRow>) -> SearchView {
        let best = self.found.as_ref().filter(|_| self.filter == SearchFilter::All);
        let best = best.and_then(|found| found.best.as_ref()).map(item_card);
        let cards = self.cards();
        let shows_nothing = best.is_none() && tracks.is_empty() && cards.is_empty();
        let status = self.found.as_ref().map(|found| &found.status);
        let busy = match status {
            _ if self.is_blank() || !shows_nothing => BusyState::Ready,
            None | Some(SearchStatus::Loading) => BusyState::Loading,
            Some(SearchStatus::Failed(error)) => BusyState::Failed(error.clone()),
            Some(SearchStatus::Ready { .. }) => BusyState::Ready,
        };
        // Under what was found, nothing says that the following page failed: it can be asked for
        // again like any other.
        let has_more = match status {
            Some(SearchStatus::Ready { has_more }) => *has_more,
            Some(SearchStatus::Failed(_)) => !shows_nothing,
            None | Some(SearchStatus::Loading) => false,
        };
        SearchView {
            no_match: !self.is_blank() && shows_nothing && busy == BusyState::Ready,
            has_more: has_more && self.filter != SearchFilter::All,
            has_failed: self.has_failed(),
            busy,
            query: Arc::clone(&self.query),
            filter: self.filter,
            recent: self.recent.clone(),
            best,
            tracks,
            cards,
        }
    }
}

fn find_in(results: &SearchResults, uri: &MediaUri) -> Option<MediaItem> {
    match uri {
        MediaUri::Track(id) => {
            results.tracks.iter().find(|track| track.id == *id).cloned().map(Into::into)
        }
        MediaUri::Album(id) => {
            results.albums.iter().find(|album| album.id == *id).cloned().map(Into::into)
        }
        MediaUri::Artist(id) => {
            results.artists.iter().find(|artist| artist.id == *id).cloned().map(Into::into)
        }
        MediaUri::Playlist(id) => {
            results.playlists.iter().find(|playlist| playlist.id == *id).cloned().map(Into::into)
        }
    }
}

#[cfg(test)]
mod tests {
    use sillon_application::{ports::PortError, testing::sample};

    use super::*;

    const START: Duration = Duration::from_secs(10);

    fn found(status: SearchStatus) -> Found {
        Found {
            query: "a".into(),
            best: Some(sample::artist("best").into()),
            results: SearchResults {
                tracks: sample::tracks("a b c d e f g"),
                artists: vec![sample::artist("best")],
                albums: ["1", "2", "3", "4"].map(sample::album).to_vec(),
                playlists: Vec::new(),
            },
            status,
        }
    }

    fn tab(status: SearchStatus) -> SearchTab {
        let mut tab = SearchTab::default();
        tab.type_query("a", START);
        tab.received(found(status));
        tab
    }

    fn empty(status: SearchStatus) -> SearchTab {
        let mut tab = tab(status.clone());
        tab.received(Found { best: None, results: SearchResults::default(), ..found(status) });
        tab
    }

    #[test]
    fn the_query_leaves_after_a_pause_in_typing() {
        let mut tab = SearchTab::default();
        tab.type_query("a", START);
        assert_eq!(tab.take_due(START), None);
        tab.type_query("ab", START + TYPING_PAUSE / 2);
        assert_eq!(tab.take_due(START + TYPING_PAUSE), None);
        assert_eq!(tab.take_due(START + TYPING_PAUSE * 2).as_deref(), Some("ab"));
        assert_eq!(tab.take_due(START + TYPING_PAUSE * 9), None, "sent once");
    }

    #[test]
    fn submitting_does_not_wait_nor_send_twice() {
        let mut tab = SearchTab::default();
        tab.type_query("a", START);
        assert_eq!(&*tab.submit(), "a");
        assert_eq!(tab.due(), None);
    }

    #[test]
    fn the_overview_is_short_and_a_filter_shows_everything() {
        let mut tab = tab(SearchStatus::Ready { has_more: true });
        assert_eq!((tab.tracks().len(), tab.cards().len()), (5, 4));
        assert!(!tab.view(Vec::new()).has_more, "the overview does not grow");
        tab.filter = SearchFilter::Tracks;
        assert_eq!((tab.tracks().len(), tab.cards().len()), (7, 0));
        assert!(tab.view(Vec::new()).has_more);
        tab.filter = SearchFilter::Albums;
        assert_eq!((tab.tracks().len(), tab.cards().len()), (0, 4));
    }

    #[test]
    fn erasing_the_query_shows_the_recent_searches_even_if_an_answer_arrives_late() {
        let mut tab = tab(SearchStatus::Loading);
        tab.type_query(" ", START);
        tab.received(found(SearchStatus::Ready { has_more: false }));
        let view = tab.view(Vec::new());
        assert_eq!((view.busy, view.best, view.no_match), (BusyState::Ready, None, false));
    }

    #[test]
    fn an_empty_answer_says_what_happened() {
        let view = |status| empty(status).view(Vec::new());
        assert_eq!(view(SearchStatus::Loading).busy, BusyState::Loading);
        let offline = view(SearchStatus::Failed(PortError::Offline));
        assert_eq!(offline.busy, BusyState::Failed(PortError::Offline));
        assert!(!offline.no_match && !offline.has_more, "it offers to try again");
        assert!(view(SearchStatus::Ready { has_more: false }).no_match);
    }

    #[test]
    fn local_results_stay_when_the_service_does_not_answer() {
        let view = tab(SearchStatus::Failed(PortError::Offline)).view(Vec::new());
        assert_eq!(view.busy, BusyState::Ready);
        assert!(view.best.is_some());
        assert!(!view.has_more, "the overview does not grow");
    }
}
