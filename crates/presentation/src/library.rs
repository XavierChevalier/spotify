//! The library tab: one list out of four listings.

use std::sync::Arc;

use sillon_application::{
    library::{Library, MediaItem},
    ports::{LibraryKind, PortError, PortResult},
};
use sillon_domain::{Album, Artist, MediaUri, Playlist, normalize};

use crate::{
    BusyState, LibraryFilter, LibraryItem, LibrarySort, LibraryView,
    describe::{album_card, artist_card, item_card, playlist_card},
    filter::Filter,
};

#[derive(Debug, Default)]
pub struct LibraryTab {
    playlists: Vec<Playlist>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    liked: u32,
    pub filter: LibraryFilter,
    pub sort: LibrarySort,
    pub grid: bool,
    pub query: Arc<str>,
    pub syncing: bool,
    pub failure: Option<PortError>,
}

impl LibraryTab {
    /// Reads one listing again. When it cannot be read, the last known one stays.
    pub fn read(&mut self, library: &Library, kind: LibraryKind) {
        let read = match kind {
            LibraryKind::LikedTracks => {
                library.liked_tracks().map(|tracks| self.liked = tracks.len() as u32)
            }
            LibraryKind::Albums => library.albums().map(|albums| self.albums = albums),
            LibraryKind::Artists => library.artists().map(|artists| self.artists = artists),
            LibraryKind::Playlists => {
                library.playlists().map(|playlists| self.playlists = playlists)
            }
        };
        if let Err(error) = read {
            log::warn!("a listing of the library cannot be read: {error}");
        }
    }

    pub fn synced(&mut self, result: PortResult<()>) {
        self.syncing = false;
        self.failure = result.err();
    }

    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    pub fn find(&self, uri: &MediaUri) -> Option<MediaItem> {
        match uri {
            MediaUri::Track(_) => None,
            MediaUri::Album(id) => {
                self.albums.iter().find(|album| album.id == *id).cloned().map(Into::into)
            }
            MediaUri::Artist(id) => {
                self.artists.iter().find(|artist| artist.id == *id).cloned().map(Into::into)
            }
            MediaUri::Playlist(id) => {
                self.playlists.iter().find(|playlist| playlist.id == *id).cloned().map(Into::into)
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.liked == 0
            && self.playlists.is_empty()
            && self.albums.is_empty()
            && self.artists.is_empty()
    }

    pub fn view(&self) -> LibraryView {
        let items = self.items();
        let busy = match &self.failure {
            _ if !self.is_empty() => BusyState::Ready,
            _ if self.syncing => BusyState::Loading,
            Some(error) => BusyState::Failed(error.clone()),
            None => BusyState::Ready,
        };
        LibraryView {
            busy,
            syncing: self.syncing,
            filter: self.filter,
            sort: self.sort,
            grid: self.grid,
            query: Arc::clone(&self.query),
            items,
        }
    }

    fn items(&self) -> Vec<LibraryItem> {
        let shows = |filter| self.filter == LibraryFilter::All || self.filter == filter;
        let mut found: Vec<Entry> = Vec::new();
        if shows(LibraryFilter::Playlists) {
            found.extend(self.playlists.iter().map(|playlist| Entry {
                creator: Arc::clone(&playlist.owner.name),
                card: playlist_card(playlist),
            }));
        }
        if shows(LibraryFilter::Albums) {
            found.extend(self.albums.iter().map(|album| Entry {
                creator: album.artist_line().into(),
                card: album_card(album),
            }));
        }
        if shows(LibraryFilter::Artists) {
            found.extend(self.artists.iter().map(|artist| Entry {
                creator: Arc::clone(&artist.name),
                card: artist_card(artist),
            }));
        }
        let filter = Filter::new(&self.query);
        found.retain(|entry| filter.accepts(&[&entry.card.title, &entry.creator]));
        match self.sort {
            // The order of the service, newest first, kind after kind: it gives no date to
            // compare a playlist with an album.
            LibrarySort::Recent => {}
            LibrarySort::Name => found.sort_by_cached_key(|entry| normalize(&entry.card.title)),
            LibrarySort::Creator => found.sort_by_cached_key(|entry| {
                (normalize(&entry.creator), normalize(&entry.card.title))
            }),
        }
        let liked = (filter.is_blank() && self.liked > 0 && shows(LibraryFilter::Playlists))
            .then_some(LibraryItem::LikedTracks { count: self.liked });
        liked.into_iter().chain(found.into_iter().map(|it| LibraryItem::Card(it.card))).collect()
    }

    /// Playlists the user can add tracks to.
    pub fn picker(&self, editable: impl Fn(&Playlist) -> bool) -> Vec<crate::Card> {
        self.playlists
            .iter()
            .filter(|playlist| editable(playlist))
            .map(|playlist| item_card(&playlist.clone().into()))
            .collect()
    }
}

struct Entry {
    creator: Arc<str>,
    card: crate::Card,
}

#[cfg(test)]
mod tests {
    use sillon_application::testing::sample;

    use super::*;

    fn tab() -> LibraryTab {
        let mut zebra = sample::playlist("zebra");
        zebra.name = "Zèbre".into();
        zebra.owner.name = "Ana".into();
        let mut album = sample::album("b");
        album.title = "écume".into();
        album.artists[0].name = "Zoé".into();
        let mut artist = sample::artist("m");
        artist.name = "Milo".into();
        LibraryTab {
            playlists: vec![zebra],
            albums: vec![album],
            artists: vec![artist],
            liked: 3,
            ..LibraryTab::default()
        }
    }

    fn titles(tab: &LibraryTab) -> Vec<String> {
        let name = |item: LibraryItem| match item {
            LibraryItem::LikedTracks { count } => format!("<{count} liked>"),
            LibraryItem::Card(card) => card.title.to_string(),
        };
        tab.view().items.into_iter().map(name).collect()
    }

    #[test]
    fn liked_tracks_come_first_whatever_the_order() {
        let mut tab = tab();
        assert_eq!(titles(&tab), ["<3 liked>", "Zèbre", "écume", "Milo"]);
        tab.sort = LibrarySort::Name;
        assert_eq!(titles(&tab), ["<3 liked>", "écume", "Milo", "Zèbre"]);
        tab.sort = LibrarySort::Creator;
        assert_eq!(titles(&tab), ["<3 liked>", "Zèbre", "Milo", "écume"]);
    }

    #[test]
    fn a_filter_keeps_one_kind() {
        let mut tab = tab();
        for (filter, expected) in [
            (LibraryFilter::Playlists, vec!["<3 liked>", "Zèbre"]),
            (LibraryFilter::Albums, vec!["écume"]),
            (LibraryFilter::Artists, vec!["Milo"]),
        ] {
            tab.filter = filter;
            assert_eq!(titles(&tab), expected);
        }
    }

    #[test]
    fn searching_looks_at_names_and_creators_and_ignores_accents() {
        let mut tab = tab();
        tab.query = "zebre".into();
        assert_eq!(titles(&tab), ["Zèbre"]);
        tab.query = "zoe".into();
        assert_eq!(titles(&tab), ["écume"]);
        tab.query = "  ".into();
        assert_eq!(titles(&tab).len(), 4);
    }

    #[test]
    fn an_empty_library_says_why_only_when_there_is_nothing_to_show() {
        let mut empty = LibraryTab { syncing: true, ..LibraryTab::default() };
        assert_eq!(empty.view().busy, BusyState::Loading);
        empty.synced(Err(PortError::Offline));
        assert_eq!(empty.view().busy, BusyState::Failed(PortError::Offline));
        empty.synced(Ok(()));
        assert_eq!(empty.view().busy, BusyState::Ready);

        let mut known = tab();
        known.synced(Err(PortError::Offline));
        assert_eq!(known.view().busy, BusyState::Ready);
    }
}
