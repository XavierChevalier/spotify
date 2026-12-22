//! Pages, search and library: asking for them and receiving them.

use std::sync::Arc;

use sillon_application::{
    Notice,
    library::{Browse, HomePage, MediaItem},
    ports::{LibraryKind, PortError, PortResult},
};
use sillon_domain::MediaUri;

use super::{Controller, Refresh, sheet::Sheet};
use crate::{
    BusyState, Route, Tab,
    library::LibraryTab,
    message::{Answer, PageContent, Visit},
    page::Page,
    screen::Region,
};

impl Controller {
    // --- Home ------------------------------------------------------------------------------------

    pub(super) fn load_home(&mut self) {
        self.home.asked_at = self.now();
        if self.home.page.sections.is_empty() {
            self.home.busy = BusyState::Loading;
        }
        let post = self.post();
        self.cases.home.load(Arc::new(move |result| post(Answer::Home(result).into())));
        self.touch(&[Region::Home]);
    }

    pub(super) fn home_loaded(&mut self, result: PortResult<HomePage>) {
        self.home.busy = match result {
            Ok(page) => {
                self.home.page = page;
                BusyState::Ready
            }
            Err(_) if !self.home.page.sections.is_empty() => BusyState::Ready,
            Err(error) => BusyState::Failed(error),
        };
        self.touch(&[Region::Home]);
    }

    // --- The open page ---------------------------------------------------------------------------

    pub(super) fn open_page(&mut self) {
        let route = self.navigation.page().cloned();
        let known = route.as_ref().and_then(route_uri).and_then(|uri| self.find(&uri));
        self.page = route.and_then(|route| Page::new(&route, known));
        self.load_page();
    }

    pub(super) fn load_page(&mut self) {
        self.load_page_with(&Arc::clone(&self.cases.browse));
    }

    fn load_page_with(&mut self, browse: &Arc<Browse>) {
        self.visit.0 += 1;
        self.touch(&[Region::Page]);
        let Some(route) = self.navigation.page().cloned() else { return };
        let (post, visit) = (self.post(), self.visit);
        match route {
            Route::Album(id) => browse.album(
                &id,
                Arc::new(move |result| {
                    post(Answer::Page(visit, result.map(PageContent::Album)).into());
                }),
            ),
            Route::Playlist(id) => browse.playlist(
                &id,
                Arc::new(move |result| {
                    post(Answer::Page(visit, result.map(PageContent::Playlist)).into());
                }),
            ),
            Route::Artist(id) => browse.artist(
                &id,
                Arc::new(move |result| {
                    post(Answer::Page(visit, result.map(PageContent::Artist)).into());
                }),
            ),
            Route::LikedTracks => self.read_liked_page(),
            Route::Settings | Route::Equalizer => {}
        }
    }

    fn read_liked_page(&mut self) {
        let Some(Page::Collection(page)) = &mut self.page else { return };
        if !page.is_liked_tracks() {
            return;
        }
        match self.cases.library.liked_tracks() {
            Ok(tracks) => page.show_liked(tracks),
            Err(error) => {
                if let Some(page) = &mut self.page {
                    page.fail(error);
                }
            }
        }
        self.touch(&[Region::Page]);
    }

    pub(super) fn page_loaded(&mut self, visit: Visit, result: PortResult<PageContent>) {
        let Some(page) = self.page.as_mut().filter(|_| visit == self.visit) else { return };
        let failure = result.as_ref().err().filter(|_| page.is_ready()).cloned();
        match (page, result) {
            (Page::Collection(page), Ok(PageContent::Album(detail))) => page.show_album(detail),
            (Page::Collection(page), Ok(PageContent::Playlist(detail))) => {
                page.show_playlist(detail);
            }
            (Page::Artist(page), Ok(PageContent::Artist(content))) => page.show(content),
            (page, Err(error)) => page.fail(error),
            _ => {}
        }
        self.touch(&[Region::Page]);
        self.refreshed(Refresh::Page(visit), failure);
    }

    // --- Search ----------------------------------------------------------------------------------

    pub(super) fn send_query(&self, query: &str) {
        let post = self.post();
        self.cases.search.search(query, Arc::new(move |found| post(Answer::Search(found).into())));
    }

    /// The user pressed "search": what they typed was not on its way to something else.
    pub(super) fn submit_search(&mut self) {
        let query = self.search.submit();
        self.send_query(&query);
        self.remember_search();
    }

    pub(super) fn search_again(&mut self, row: usize) {
        let Some(text) = self.search.recent.get(row).cloned() else { return };
        self.search.type_query(&text, self.now());
        self.touch(&[Region::Search]);
        self.submit_search();
    }

    /// To call when the user picks a result: that is when a search was useful.
    pub(super) fn remember_search(&mut self) {
        if !self.search.is_blank() {
            let query = self.search.submit();
            self.cases.search.remember(&query);
            self.read_recent_searches();
        }
    }

    pub(super) fn read_recent_searches(&mut self) {
        self.search.recent = self.cases.search.recent().into_iter().map(Into::into).collect();
        self.touch(&[Region::Search]);
    }

    // --- Library ---------------------------------------------------------------------------------

    pub(super) fn arrange(&mut self, change: impl FnOnce(&mut LibraryTab)) {
        change(&mut self.library);
        self.touch(&[Region::Library]);
    }

    pub(super) fn sync(&mut self) {
        self.sync_due = None;
        self.synced_at = self.now();
        self.library.syncing = true;
        let post = self.post();
        self.cases.library.sync(move |result| post(Answer::Synced(result).into()));
        self.touch(&[Region::Library]);
    }

    pub(super) fn synced(&mut self, result: PortResult<()>) {
        let failure = result.as_ref().err().filter(|_| !self.library.is_empty()).cloned();
        self.refreshed(Refresh::Library, failure);
        if let Err(PortError::RateLimited { retry_after }) = result {
            // A large library takes several rounds: what is known so far stays on screen.
            self.sync_due = Some(self.now() + retry_after);
            return;
        }
        self.library.synced(result);
        self.touch(&[Region::Library]);
    }

    pub(super) fn library_changed(&mut self, kind: LibraryKind) {
        self.library.read(&self.cases.library, kind);
        if kind == LibraryKind::LikedTracks {
            self.read_liked_page();
            self.tell_player_what_is_liked();
            self.touch(&[Region::Search, Region::Player, Region::Queue]);
        }
        self.touch(&[Region::Library, Region::Page, Region::Sheet]);
    }

    pub(super) fn toggle_like(&mut self, uri: &MediaUri) {
        let Some(item) = self.find(uri) else {
            log::warn!("nothing on screen has the address that was liked");
            return;
        };
        if self.is_saved(uri) {
            self.cases.library.remove(item);
        } else {
            self.cases.library.add(item);
        }
    }

    // --- Whatever is on screen -------------------------------------------------------------------

    pub(super) fn load_more(&self) {
        if self.navigation.page().is_none() && self.navigation.tab() == Tab::Search {
            self.cases.search.more();
        }
    }

    /// Asks again for what is in front of the user: pulled down, or "try again".
    pub(super) fn refresh(&mut self) {
        if matches!(self.sheet, Some(Sheet::Devices)) {
            return self.show_devices();
        }
        if self.navigation.is_lyrics_open() {
            return self.load_lyrics(true);
        }
        let keeps_content = match (self.navigation.page(), self.navigation.tab()) {
            (Some(Route::LikedTracks), _) | (None, Tab::Library) => {
                self.sync();
                self.refresh = Some(Refresh::Library);
                !self.library.is_empty()
            }
            (Some(_), _) => {
                self.load_page_with(&self.cases.browse.insisting());
                self.refresh = Some(Refresh::Page(self.visit));
                self.page.as_ref().is_some_and(Page::is_ready)
            }
            (None, Tab::Listen) => {
                self.load_home();
                !self.home.page.sections.is_empty()
            }
            (None, Tab::Search) => {
                if self.search.has_failed() {
                    self.cases.search.more();
                }
                false
            }
        };
        // Known at once, and the use cases do not report a failure behind a page they had kept.
        if keeps_content && !self.online {
            self.refresh = None;
            self.notify(Notice::ActionFailed(PortError::Offline));
        }
    }

    /// `failure` is why what was on screen could not be renewed.
    fn refreshed(&mut self, which: Refresh, failure: Option<PortError>) {
        if self.refresh.take_if(|asked| *asked == which).is_some()
            && let Some(error) = failure
        {
            self.notify(Notice::ActionFailed(error));
        }
    }

    /// Playlists the user can add tracks to.
    pub(super) fn is_editable(&self, item: &MediaItem) -> bool {
        match (item, self.user()) {
            (MediaItem::Playlist(playlist), Some(user)) => playlist.is_editable_by(user),
            _ => false,
        }
    }
}

fn route_uri(route: &Route) -> Option<MediaUri> {
    match route {
        Route::Album(id) => Some(MediaUri::Album(id.clone())),
        Route::Artist(id) => Some(MediaUri::Artist(id.clone())),
        Route::Playlist(id) => Some(MediaUri::Playlist(id.clone())),
        Route::LikedTracks | Route::Settings | Route::Equalizer => None,
    }
}
