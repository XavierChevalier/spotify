//! The page open on a tab: an album, a playlist, the liked tracks or an artist.

use std::{sync::Arc, time::Duration};

use sillon_application::{
    library::{ArtistPage, MediaItem},
    ports::{AlbumDetail, PlaylistDetail, PortError},
};
use sillon_domain::{
    AlbumId, AlbumKind, ArtistId, MediaUri, PlayContext, Playlist, PlaylistId, Track,
};

use crate::{
    ArtistView, BusyState, CollectionHeader, CollectionKind, CollectionView, Route, Subtitle,
    TrackRow,
    describe::{album_card, album_subtitle, artist_card, large, playlist_subtitle},
    filter::Filter,
};

#[derive(Debug)]
pub enum Page {
    Collection(CollectionPage),
    Artist(ArtistState),
}

/// What a page asks to play.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub context: PlayContext,
    pub tracks: Vec<Track>,
    pub start: Option<usize>,
    /// The page itself, to resume it later from the home page.
    pub item: Option<MediaItem>,
}

impl Page {
    /// An empty page. `known` is what the place it is opened from says about it: its name and
    /// picture show while the rest loads.
    pub fn new(route: &Route, known: Option<MediaItem>) -> Option<Self> {
        let source = match (route, known) {
            (Route::Album(id), Some(MediaItem::Album(album))) => {
                Source::Album(id.clone(), Some(album))
            }
            (Route::Album(id), _) => Source::Album(id.clone(), None),
            (Route::Playlist(id), Some(MediaItem::Playlist(playlist))) => {
                Source::Playlist(id.clone(), Some(playlist))
            }
            (Route::Playlist(id), _) => Source::Playlist(id.clone(), None),
            (Route::LikedTracks, _) => Source::LikedTracks,
            (Route::Artist(id), known) => {
                let artist = match known {
                    Some(MediaItem::Artist(artist)) => Some(artist),
                    _ => None,
                };
                let page = artist.map(|artist| ArtistPage {
                    artist,
                    albums: Vec::new(),
                    popular: Vec::new(),
                    related: Vec::new(),
                });
                return Some(Self::Artist(ArtistState {
                    id: id.clone(),
                    page,
                    busy: BusyState::Loading,
                }));
            }
            (Route::Settings | Route::Equalizer, _) => return None,
        };
        Some(Self::Collection(CollectionPage {
            source,
            busy: BusyState::Loading,
            tracks: None,
            shown: Vec::new(),
            hidden: false,
            filter: Arc::default(),
        }))
    }

    pub fn context(&self) -> PlayContext {
        match self {
            Self::Collection(page) => page.source.context(),
            Self::Artist(page) => PlayContext::Artist(page.id.clone()),
        }
    }

    pub fn uri(&self) -> Option<MediaUri> {
        self.context().uri()
    }

    pub fn item(&self) -> Option<MediaItem> {
        match self {
            Self::Collection(page) => match &page.source {
                Source::Album(_, album) => album.clone().map(Into::into),
                Source::Playlist(_, playlist) => playlist.clone().map(Into::into),
                Source::LikedTracks => None,
            },
            Self::Artist(page) => page.page.as_ref().map(|page| page.artist.clone().into()),
        }
    }

    /// Plays from a row, or the whole page. `None` when there is nothing to play.
    pub fn selection(&self, row: Option<usize>) -> Option<Selection> {
        let (tracks, start, hidden) = match self {
            Self::Collection(page) => {
                let start = row.map(|row| page.shown.get(row).copied());
                (page.tracks(), start, page.hidden)
            }
            Self::Artist(page) => {
                let popular = page.page.as_ref().map_or(&[][..], |page| &page.popular);
                (popular, row.map(|row| (row < popular.len()).then_some(row)), true)
            }
        };
        let start = match start {
            None => None,
            Some(start) => Some(start?),
        };
        // Another player can play an album, a playlist or an artist without knowing its tracks.
        let playable = !tracks.is_empty() || (hidden && self.uri().is_some());
        playable.then(|| Selection {
            context: self.context(),
            tracks: tracks.to_vec(),
            start,
            item: self.item(),
        })
    }

    pub fn find(&self, uri: &MediaUri) -> Option<MediaItem> {
        if let Some(item) = self.item().filter(|item| item.uri() == *uri) {
            return Some(item);
        }
        let find_track = |tracks: &[Track]| {
            tracks.iter().find(|track| track.uri() == *uri).cloned().map(MediaItem::from)
        };
        match self {
            Self::Collection(page) => find_track(page.tracks()),
            Self::Artist(ArtistState { page: Some(page), .. }) => find_track(&page.popular)
                .or_else(|| {
                    page.albums.iter().find(|album| album.uri() == *uri).cloned().map(Into::into)
                })
                .or_else(|| {
                    page.related.iter().find(|other| other.uri() == *uri).cloned().map(Into::into)
                }),
            Self::Artist(_) => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        let busy = match self {
            Self::Collection(page) => &page.busy,
            Self::Artist(page) => &page.busy,
        };
        *busy == BusyState::Ready
    }

    /// The page could not be loaded. Content that was shown before stays.
    pub fn fail(&mut self, error: PortError) {
        let busy = match self {
            Self::Collection(page) => &mut page.busy,
            Self::Artist(page) => &mut page.busy,
        };
        if *busy != BusyState::Ready {
            *busy = BusyState::Failed(error);
        }
    }
}

// --- Collections ---------------------------------------------------------------------------------

#[derive(Debug)]
enum Source {
    Album(AlbumId, Option<sillon_domain::Album>),
    Playlist(PlaylistId, Option<Playlist>),
    LikedTracks,
}

impl Source {
    fn context(&self) -> PlayContext {
        match self {
            Self::Album(id, _) => PlayContext::Album(id.clone()),
            Self::Playlist(id, _) => PlayContext::Playlist(id.clone()),
            Self::LikedTracks => PlayContext::LikedTracks,
        }
    }
}

#[derive(Debug)]
pub struct CollectionPage {
    source: Source,
    busy: BusyState,
    /// `None` as long as they are not known, which differs from an empty page.
    tracks: Option<Vec<Track>>,
    /// Indices in `tracks` of the rows that match the filter.
    shown: Vec<usize>,
    /// The service does not tell the tracks.
    hidden: bool,
    filter: Arc<str>,
}

impl CollectionPage {
    pub fn show_album(&mut self, detail: AlbumDetail) {
        if let Source::Album(id, album) = &mut self.source
            && *id == detail.album.id
        {
            *album = Some(detail.album);
            self.set_tracks(Some(detail.tracks));
        }
    }

    pub fn show_playlist(&mut self, detail: PlaylistDetail) {
        if let Source::Playlist(id, playlist) = &mut self.source
            && *id == detail.playlist.id
        {
            *playlist = Some(detail.playlist);
            self.set_tracks(detail.tracks);
        }
    }

    /// Shows an edit made here. One that does not know the tracks says nothing about those of the
    /// page, nor whether the service hides them.
    pub fn show_edited(&mut self, detail: PlaylistDetail) {
        if detail.tracks.is_some() {
            self.show_playlist(detail);
        } else if self.tracks.is_none()
            && let Source::Playlist(id, playlist) = &mut self.source
            && *id == detail.playlist.id
        {
            *playlist = Some(detail.playlist);
        }
    }

    pub fn show_liked(&mut self, tracks: Vec<Track>) {
        if matches!(self.source, Source::LikedTracks) {
            self.set_tracks(Some(tracks));
        }
    }

    fn set_tracks(&mut self, tracks: Option<Vec<Track>>) {
        self.hidden = tracks.is_none();
        self.tracks = tracks;
        self.busy = BusyState::Ready;
        self.sift();
    }

    pub fn set_filter(&mut self, text: &str) {
        self.filter = text.into();
        self.sift();
    }

    fn sift(&mut self) {
        let filter = Filter::new(&self.filter);
        let matches = |track: &Track| {
            filter.is_blank()
                || filter.accepts(&[&track.title, &track.album.title, &track.artist_line()])
        };
        let shown = self.tracks().iter().enumerate().filter(|(_, track)| matches(track));
        self.shown = shown.map(|(index, _)| index).collect();
    }

    pub const fn is_liked_tracks(&self) -> bool {
        matches!(self.source, Source::LikedTracks)
    }

    fn tracks(&self) -> &[Track] {
        self.tracks.as_deref().unwrap_or_default()
    }

    pub fn shown(&self) -> impl Iterator<Item = &Track> {
        self.shown.iter().map(|&index| &self.tracks()[index])
    }

    /// The playlist as the user sees it, to edit it. `None` on other pages.
    pub fn playlist(&self) -> Option<PlaylistDetail> {
        let Source::Playlist(_, Some(playlist)) = &self.source else { return None };
        Some(PlaylistDetail { playlist: playlist.clone(), tracks: self.tracks.clone() })
    }

    /// Positions in the playlist of two rows of the page.
    pub fn positions(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        Some((*self.shown.get(from)?, *self.shown.get(to)?))
    }

    pub fn view(
        &self,
        mut rows: Vec<TrackRow>,
        saved: bool,
        editable: bool,
        playing: bool,
    ) -> CollectionView {
        let tracks = self.tracks();
        let total: Duration = tracks.iter().map(|track| track.duration).sum();
        let count = tracks.len() as u32;
        let mut header = match &self.source {
            Source::Album(_, Some(album)) => CollectionHeader {
                kind: CollectionKind::Album,
                title: Arc::clone(&album.title),
                subtitle: album_subtitle(album),
                artwork: large(&album.artwork),
                track_count: album.total_tracks,
                ..CollectionHeader::default()
            },
            Source::Playlist(_, Some(playlist)) => CollectionHeader {
                kind: CollectionKind::Playlist,
                title: Arc::clone(&playlist.name),
                subtitle: playlist_subtitle(playlist),
                description: Arc::clone(&playlist.description),
                artwork: large(&playlist.artwork),
                track_count: playlist.total_tracks,
                ..CollectionHeader::default()
            },
            Source::Album(..) => {
                CollectionHeader { kind: CollectionKind::Album, ..CollectionHeader::default() }
            }
            Source::Playlist(..) => {
                CollectionHeader { kind: CollectionKind::Playlist, ..CollectionHeader::default() }
            }
            Source::LikedTracks => CollectionHeader {
                kind: CollectionKind::LikedTracks,
                subtitle: Subtitle::TrackCount(count),
                ..CollectionHeader::default()
            },
        };
        if header.kind == CollectionKind::Album {
            // The picture is the same for all, and already on the page.
            for row in &mut rows {
                row.artwork = None;
            }
        }
        if count > 0 {
            header.track_count = count;
        }
        CollectionView {
            busy: if rows.is_empty() && tracks.is_empty() {
                self.busy.clone()
            } else {
                BusyState::Ready
            },
            header: CollectionHeader {
                uri: self.source.context().uri(),
                total,
                saved,
                editable,
                ..header
            },
            tracks: rows.into(),
            hidden_content: self.hidden,
            filter: Arc::clone(&self.filter),
            playing,
        }
    }
}

// --- Artists ---------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct ArtistState {
    id: ArtistId,
    page: Option<ArtistPage>,
    busy: BusyState,
}

impl ArtistState {
    pub fn show(&mut self, page: ArtistPage) {
        if page.artist.id == self.id {
            self.page = Some(page);
            self.busy = BusyState::Ready;
        }
    }

    pub fn popular(&self) -> &[Track] {
        self.page.as_ref().map_or(&[], |page| &page.popular)
    }

    pub fn view(&self, popular: Vec<TrackRow>, followed: bool, playing: bool) -> ArtistView {
        let mut view = ArtistView {
            busy: self.busy.clone(),
            uri: Some(MediaUri::Artist(self.id.clone())),
            followed,
            popular,
            playing,
            ..ArtistView::default()
        };
        if let Some(page) = &self.page {
            view.name = Arc::clone(&page.artist.name);
            view.artwork = large(&page.artist.artwork);
            let (singles, albums): (Vec<_>, Vec<_>) =
                page.albums.iter().partition(|album| album.kind == AlbumKind::Single);
            view.albums = albums.into_iter().map(album_card).collect();
            view.singles = singles.into_iter().map(album_card).collect();
            view.related = page.related.iter().map(artist_card).collect();
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use sillon_application::testing::sample;

    use super::*;

    fn collection(page: &mut Page) -> &mut CollectionPage {
        match page {
            Page::Collection(page) => page,
            Page::Artist(_) => panic!("not a collection"),
        }
    }

    fn album_page(tracks: &str) -> Page {
        let mut page = Page::new(&Route::Album("x".into()), None).unwrap();
        let detail = AlbumDetail { album: sample::album("x"), tracks: sample::tracks(tracks) };
        collection(&mut page).show_album(detail);
        page
    }

    #[test]
    fn the_name_shows_while_the_tracks_load() {
        let route = Route::Album("x".into());
        let mut page = Page::new(&route, Some(sample::album("x").into())).unwrap();
        let view = collection(&mut page).view(Vec::new(), false, false, false);
        assert_eq!((&*view.header.title, view.busy), ("Album x", BusyState::Loading));
        assert_eq!(view.header.track_count, 10);
    }

    #[test]
    fn a_row_plays_the_right_track_when_the_page_is_filtered() {
        let mut page = album_page("one two three");
        collection(&mut page).set_filter("three");
        let selection = page.selection(Some(0)).unwrap();
        assert_eq!((selection.start, selection.tracks.len()), (Some(2), 3));
        assert_eq!(selection.context, PlayContext::Album("x".into()));
        assert_eq!(page.selection(Some(1)), None, "no such row");
        assert_eq!(page.selection(None).unwrap().start, None);
    }

    #[test]
    fn a_page_without_tracks_plays_only_if_another_player_can_open_it() {
        assert_eq!(album_page("").selection(None), None);
        let mut hidden = Page::new(&Route::Playlist("p".into()), None).unwrap();
        assert_eq!(hidden.selection(None), None, "still loading");
        let detail = PlaylistDetail { playlist: sample::playlist("p"), tracks: None };
        collection(&mut hidden).show_playlist(detail);
        assert_eq!(hidden.selection(None).unwrap().context, PlayContext::Playlist("p".into()));
    }

    #[test]
    fn an_edit_without_tracks_does_not_pass_for_the_content_of_the_page() {
        let edited = |name: &str| PlaylistDetail {
            playlist: Playlist { name: name.into(), ..sample::playlist("p") },
            tracks: None,
        };
        let known = Some(sample::playlist("p").into());
        let mut page = Page::new(&Route::Playlist("p".into()), known).unwrap();
        let page = collection(&mut page);
        page.show_edited(edited("Rain"));
        assert_eq!(page.playlist(), Some(edited("Rain")), "its tracks are still not known");
        let view = page.view(Vec::new(), false, true, false);
        assert_eq!((view.busy, view.hidden_content), (BusyState::Loading, false));

        let loaded =
            PlaylistDetail { playlist: sample::playlist("p"), tracks: Some(sample::tracks("a")) };
        page.show_playlist(loaded.clone());
        page.show_edited(edited("Rain"));
        assert_eq!(page.playlist(), Some(loaded), "the edit was made on another version");
    }

    #[test]
    fn the_answer_for_another_page_is_ignored() {
        let mut page = Page::new(&Route::Album("other".into()), None).unwrap();
        let detail = AlbumDetail { album: sample::album("x"), tracks: sample::tracks("a") };
        collection(&mut page).show_album(detail);
        assert_eq!(collection(&mut page).shown().count(), 0);
    }

    #[test]
    fn filtering_looks_at_titles_albums_and_artists() {
        let mut page = album_page("one two");
        let page = collection(&mut page);
        for (text, count) in [("", 2), ("artist two", 1), ("album one", 1), ("nothing", 0)] {
            page.set_filter(text);
            assert_eq!(page.shown().count(), count, "{text:?}");
        }
    }

    #[test]
    fn albums_and_singles_of_an_artist_are_apart() {
        let mut page = Page::new(&Route::Artist("ana".into()), None).unwrap();
        let mut single = sample::album("single");
        single.kind = AlbumKind::Single;
        let Page::Artist(state) = &mut page else { panic!("not an artist") };
        state.show(ArtistPage {
            artist: sample::artist("ana"),
            albums: vec![sample::album("long"), single],
            popular: sample::tracks("a b"),
            related: vec![sample::artist("bea")],
        });
        let view = state.view(Vec::new(), true, false);
        assert_eq!((view.albums.len(), view.singles.len(), view.related.len()), (1, 1, 1));
        assert_eq!(view.albums[0].uri, sample::album("long").uri());
        assert_eq!(page.selection(Some(1)).unwrap().start, Some(1));
        assert_eq!(page.selection(Some(2)), None);
    }
}
