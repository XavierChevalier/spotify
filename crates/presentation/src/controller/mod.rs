//! Turns intents into calls to the use cases, and what they answer into views.
//!
//! The controller lives on one thread and never waits: whatever takes time comes back later as a
//! [`Message`]. All its state is here, and nothing else changes it.

mod account;
mod browse;
mod playback;
mod render;
mod sheet;

use std::{fmt, sync::Arc, time::Duration};

use sillon_application::{
    AccountState, AppEvent, Notice, PlaybackSnapshot, PlaybackStatus,
    account::{Account, PreferencesStore},
    library::{Browse, Home, HomePage, Library, MediaItem, Playlists, Search},
    playback::Player,
    ports::{AudioEngine, BrowserLauncher, Clock, LibraryKind, NativeSession, PortError},
};
use sillon_domain::{Device, Lyrics, MediaUri, PlayContext, TrackId, UserId};

use crate::{
    BusyState, Intent, Message, NoticeView, Post, View,
    describe::home_item,
    library::LibraryTab,
    message::{Answer, Inner, Order, Visit},
    navigation::{Back, Navigation},
    page::Page,
    screen::{Region, Screen},
    search::SearchTab,
};
use playback::Purpose;
use sheet::Sheet;

/// Age from which what the service said is asked again when the app comes back.
const STALE: Duration = Duration::from_mins(10);
/// Time between two looks at the clock while something may move.
const BEAT: Duration = Duration::from_secs(1);

const LISTINGS: [LibraryKind; 4] =
    [LibraryKind::LikedTracks, LibraryKind::Albums, LibraryKind::Artists, LibraryKind::Playlists];

/// What the settings act on besides the use cases.
pub trait Host: Send + Sync {
    /// Hour of the day where the user is, 0..=23.
    fn local_hour(&self) -> u8;
    /// Space the caches may take.
    fn set_cache_limit(&self, megabytes: u32);
    fn clear_caches(&self);
}

pub struct UseCases {
    pub account: Arc<Account>,
    pub preferences: Arc<PreferencesStore>,
    pub library: Arc<Library>,
    pub playlists: Arc<Playlists>,
    pub browse: Arc<Browse>,
    pub search: Arc<Search>,
    pub home: Arc<Home>,
    pub player: Player,
    pub native: Arc<dyn NativeSession>,
    pub engine: Arc<dyn AudioEngine>,
    pub browser: Arc<dyn BrowserLauncher>,
    pub clock: Arc<dyn Clock>,
    pub host: Arc<dyn Host>,
}

impl fmt::Debug for UseCases {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UseCases").finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct HomeTab {
    page: HomePage,
    busy: BusyState,
    asked_at: Duration,
}

#[derive(Debug, Default)]
struct LyricsPanel {
    /// Whose lyrics these are.
    track: Option<TrackId>,
    busy: BusyState,
    lyrics: Option<Arc<Lyrics>>,
}

#[derive(Debug, Default)]
struct DeviceList {
    busy: BusyState,
    devices: Vec<Device>,
}

/// How long to hope for what the browser brings back, once the user is back themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Patience {
    /// They are not back, or nothing was asked.
    #[default]
    Unlimited,
    Until(Duration),
    Over,
}

impl Patience {
    const fn due(self) -> Option<Duration> {
        if let Self::Until(due) = self { Some(due) } else { None }
    }
}

/// What the user asked for again. They are told when it fails; an automatic refresh stays silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refresh {
    Page(Visit),
    Library,
}

pub struct Controller {
    cases: UseCases,
    post: Post,
    screen: Screen,
    navigation: Navigation,
    /// The app is in front of the user. When it is not, nothing is drawn.
    visible: bool,
    online: bool,

    account: AccountState,
    /// Whose data is loaded, signed in or not.
    owner: Option<UserId>,
    client_id: Arc<str>,
    sign_in_error: Option<PortError>,
    patience: Patience,
    /// Just signed in: asked where the music should play.
    choosing: bool,

    home: HomeTab,
    search: SearchTab,
    library: LibraryTab,
    synced_at: Duration,
    sync_due: Option<Duration>,
    page: Option<Page>,
    visit: Visit,
    refresh: Option<Refresh>,

    playback: Arc<PlaybackSnapshot>,
    /// Name of the context being played, when it was known on starting it.
    origin: Option<(PlayContext, Arc<str>)>,
    lyrics: LyricsPanel,
    orders: Vec<(Order, Purpose)>,
    last_order: Order,

    devices: DeviceList,
    sheet: Option<Sheet>,
    notice: Option<NoticeView>,
    notices: u64,
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Controller")
            .field("navigation", &self.navigation)
            .field("visible", &self.visible)
            .finish_non_exhaustive()
    }
}

impl Controller {
    /// `post` must bring the messages back to [`handle`](Self::handle), later. The events of the
    /// use cases go there too.
    pub fn new(cases: UseCases, view: Arc<dyn View>, post: Post) -> Self {
        Self {
            cases,
            post,
            screen: Screen::new(view),
            navigation: Navigation::default(),
            visible: true,
            online: true,
            account: AccountState::SignedOut,
            owner: None,
            client_id: Arc::default(),
            sign_in_error: None,
            patience: Patience::default(),
            choosing: false,
            home: HomeTab {
                page: HomePage::default(),
                busy: BusyState::Loading,
                asked_at: Duration::ZERO,
            },
            search: SearchTab::default(),
            library: LibraryTab::default(),
            synced_at: Duration::ZERO,
            sync_due: None,
            page: None,
            visit: Visit::default(),
            refresh: None,
            playback: Arc::default(),
            origin: None,
            lyrics: LyricsPanel::default(),
            orders: Vec::new(),
            last_order: Order::default(),
            devices: DeviceList::default(),
            sheet: None,
            notice: None,
            notices: 0,
        }
    }

    /// Applies the preferences and finds the previous session. To call once, before anything else.
    pub fn start(&mut self) {
        let preferences = self.cases.preferences.get();
        self.cases.engine.configure(&preferences.audio);
        self.cases.host.set_cache_limit(preferences.cache_limit_mb);
        self.cases.player.set_autoplay(preferences.autoplay);
        self.client_id = self.cases.account.client_id().unwrap_or_default().into();
        for kind in LISTINGS {
            self.library.read(&self.cases.library, kind);
        }
        self.read_recent_searches();
        self.owner = self.cases.account.last_owner().map(|owner| owner.id);
        self.cases.account.restore();
        // Not when the event arrives: the sign-in page would flash in front of someone signed in.
        self.account_changed(self.cases.account.state());
        self.cases.player.restore();
        self.render();
    }

    /// Reacts to a message, then draws what it changed.
    pub fn handle(&mut self, message: impl Into<Message>) {
        match message.into().0 {
            Inner::Intent(intent) => self.obey(intent),
            Inner::Event(event) => self.on_event(event),
            Inner::Answer(answer) => self.on_answer(*answer),
        }
        self.render();
    }

    /// How long until [`Intent::Tick`] is needed. `None`: not before another message, so that the
    /// phone can sleep.
    pub fn next_wakeup(&self) -> Option<Duration> {
        let now = self.now();
        let playing =
            matches!(self.playback.status, PlaybackStatus::Playing | PlaybackStatus::Buffering);
        let watching = self.visible && self.is_signed_in();
        let beat = (playing || watching).then(|| self.next_beat(now));
        let due = [self.search.due(), self.sync_due, self.patience.due()];
        due.into_iter().flatten().map(|due| due.saturating_sub(now)).chain(beat).min()
    }

    /// Wakes up when the displayed time changes, or the line being sung.
    fn next_beat(&self, now: Duration) -> Duration {
        if self.playback.status != PlaybackStatus::Playing {
            return BEAT;
        }
        let position = self.playback.position_at(now);
        let second = BEAT.saturating_sub(Duration::from_nanos(position.subsec_nanos().into()));
        let line = self.lyrics.lyrics.as_ref().filter(|_| self.navigation.is_lyrics_open());
        let line = line.filter(|lyrics| lyrics.is_synced()).and_then(|lyrics| {
            lyrics.lines().iter().map(|line| line.start).find(|start| *start > position)
        });
        line.map_or(second, |start| second.min(start.saturating_sub(position)))
    }

    fn now(&self) -> Duration {
        self.cases.clock.monotonic()
    }

    fn post(&self) -> Post {
        Arc::clone(&self.post)
    }

    fn touch(&mut self, regions: &[Region]) {
        for region in regions {
            self.screen.touch(*region);
        }
    }

    // --- Messages --------------------------------------------------------------------------------

    fn obey(&mut self, intent: Intent) {
        match intent {
            Intent::Resumed => self.resumed(),
            Intent::Paused => {
                self.visible = false;
                self.patience = Patience::Unlimited;
                self.cases.player.set_foreground(false);
                self.cases.account.set_foreground(false);
            }
            Intent::Tick => self.tick(),
            Intent::Online(online) => self.set_online(online),
            Intent::Media(command) => self.media_command(command),

            Intent::SelectTab(tab) => self.navigate(|navigation| navigation.select(tab)),
            Intent::Open(route) => self.navigate(|navigation| navigation.open(route)),
            Intent::Back => self.back(),
            Intent::SetPlayerOpen(open) => self.navigate(|navigation| navigation.set_player(open)),
            Intent::SetQueueOpen(open) => self.navigate(|navigation| navigation.set_queue(open)),
            Intent::SetLyricsOpen(open) => self.navigate(|navigation| navigation.set_lyrics(open)),
            Intent::CloseSheet => self.set_sheet(None),
            Intent::DismissNotice => {
                self.notice = None;
                self.touch(&[Region::Notice]);
            }

            Intent::PlayRow(row) => self.play_row(row),
            Intent::PlayAll { uri, shuffled } => self.play_all(uri, shuffled),
            Intent::ShowActions(uri) => self.show_actions(&uri),
            Intent::Act(action) => self.act(action),
            Intent::ToggleLike(uri) => self.toggle_like(&uri),
            Intent::Enqueue(uri) => self.with_tracks(uri, Purpose::Enqueue),
            Intent::LoadMore => self.load_more(),
            Intent::Refresh => self.refresh(),

            Intent::TogglePlay => self.cases.player.toggle(),
            Intent::Next => self.cases.player.next(),
            Intent::Previous => self.cases.player.previous(),
            Intent::SeekTo(position) => self.cases.player.seek(position),
            Intent::ToggleShuffle => self.cases.player.set_shuffled(!self.playback.shuffled),
            Intent::CycleRepeat => self.cases.player.cycle_repeat(),
            Intent::SetVolume(percent) => self.cases.player.set_volume(percent),
            Intent::QueueJump(entry) => self.cases.player.jump_to(entry),
            Intent::QueueRemove(entry) => self.cases.player.remove(entry),
            Intent::QueueMove { entry, to } => self.cases.player.move_entry(entry, to),
            Intent::QueueClear => self.cases.player.clear_manual(),
            Intent::SetSleepTimer(timer) => self.set_sleep_timer(timer),
            Intent::ShowSleepTimer => self.set_sheet(Some(Sheet::SleepTimer)),
            Intent::ShowDevices => self.show_devices(),
            Intent::SelectDevice(device) => {
                self.cases.player.transfer(device);
                self.set_sheet(None);
            }
            Intent::PlayHere => {
                self.cases.player.transfer_here();
                self.set_sheet(None);
            }

            Intent::QueryChanged(text) => {
                self.search.type_query(&text, self.now());
                self.touch(&[Region::Search]);
            }
            Intent::SubmitQuery => self.submit_search(),
            Intent::SetSearchFilter(filter) => {
                self.search.filter = filter;
                self.touch(&[Region::Search]);
            }
            Intent::RecentSearchTapped(row) => self.search_again(row),
            Intent::RecentSearchRemoved(row) => {
                if let Some(text) = self.search.recent.get(row) {
                    self.cases.search.forget(text);
                    self.read_recent_searches();
                }
            }
            Intent::ClearRecentSearches => {
                self.cases.search.forget_all();
                self.read_recent_searches();
            }

            Intent::SetLibraryFilter(filter) => self.arrange(|library| library.filter = filter),
            Intent::SetLibrarySort(sort) => self.arrange(|library| library.sort = sort),
            Intent::SetLibraryGrid(grid) => self.arrange(|library| library.grid = grid),
            Intent::FilterLibrary(text) => self.arrange(|library| library.query = text.into()),
            Intent::ShowCreatePlaylist => {
                self.set_sheet(Some(Sheet::NewPlaylist { tracks: Vec::new() }));
            }
            Intent::CreatePlaylist { name, description } => {
                self.create_playlist(&name, &description);
            }
            Intent::RenamePlaylist { name, description } => {
                self.rename_playlist(&name, &description);
            }
            Intent::MovePlaylistTrack { from, to } => self.move_playlist_track(from, to),
            Intent::FilterPage(text) => {
                if let Some(Page::Collection(page)) = &mut self.page {
                    page.set_filter(&text);
                    self.touch(&[Region::Page]);
                }
            }

            Intent::ClientIdChanged(text) => self.set_client_id(&text),
            Intent::OpenDeveloperDashboard => self.open_dashboard(),
            Intent::SignIn => self.sign_in(),
            Intent::CancelSignIn => self.cases.account.cancel(),
            Intent::EnableInAppPlayback => self.enable_in_app(),
            Intent::SignOut => self.sign_out(),
            Intent::Change(change) => self.change(change),
        }
    }

    fn on_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Account(state) => self.account_changed(state),
            AppEvent::Playback(snapshot) => self.playback_changed(snapshot),
            AppEvent::LibraryChanged(kind) => self.library_changed(kind),
            AppEvent::Notice(Notice::ActionFailed(error)) if !self.is_signed_in() => {
                self.sign_in_error = Some(error);
                self.touch(&[Region::Onboarding]);
            }
            AppEvent::Notice(notice) => self.notify(notice),
        }
    }

    fn on_answer(&mut self, answer: Answer) {
        match answer {
            Answer::Home(result) => self.home_loaded(result),
            Answer::Search(found) => {
                self.search.received(found);
                self.touch(&[Region::Search]);
            }
            Answer::Page(visit, result) => self.page_loaded(visit, result),
            Answer::PlaylistEdited(detail) => {
                if let Some(Page::Collection(page)) = &mut self.page {
                    page.show_edited(detail);
                    self.touch(&[Region::Page]);
                }
            }
            Answer::Lyrics(track, result) => self.lyrics_loaded(&track, result),
            Answer::Devices(result) => {
                self.devices.busy = match result {
                    Ok(devices) => {
                        self.devices.devices = devices;
                        BusyState::Ready
                    }
                    Err(error) => BusyState::Failed(error),
                };
                self.touch(&[Region::Devices]);
            }
            Answer::Synced(result) => self.synced(result),
            Answer::Tracks(order, result) => self.tracks_loaded(order, result),
        }
    }

    // --- Life cycle ------------------------------------------------------------------------------

    fn resumed(&mut self) {
        self.visible = true;
        self.cases.player.set_foreground(true);
        self.cases.account.set_foreground(true);
        self.touch(&[Region::Home, Region::Player, Region::Queue, Region::Lyrics]);
        if !self.is_signed_in() {
            self.expect_answer();
            return;
        }
        let now = self.now();
        if now >= self.synced_at + STALE {
            self.sync();
        }
        if now >= self.home.asked_at + STALE {
            self.load_home();
        }
        self.connect_in_app();
    }

    fn tick(&mut self) {
        self.cases.player.tick();
        let now = self.now();
        if let Some(query) = self.search.take_due(now) {
            self.send_query(&query);
        }
        if self.sync_due.is_some_and(|due| due <= now) {
            self.sync();
        }
        if self.patience.due().is_some_and(|due| due <= now) {
            self.patience = Patience::Over;
            self.touch(&[Region::Onboarding]);
        }
        self.touch(&[Region::Player, Region::Lyrics]);
    }

    fn set_online(&mut self, online: bool) {
        let back = online && !self.online;
        self.online = online;
        self.touch(&[Region::Shell]);
        if back && self.is_signed_in() {
            self.sync();
            self.load_home();
            self.load_page();
            self.connect_in_app();
        }
    }

    // --- Navigation ------------------------------------------------------------------------------

    fn navigate(&mut self, change: impl FnOnce(&mut Navigation)) {
        let page = self.navigation.page().cloned();
        let was_open = self.navigation.is_player_open();
        change(&mut self.navigation);
        self.sheet = None;
        self.refresh = None;
        self.touch(&[Region::Shell, Region::Sheet]);
        if self.navigation.page() != page.as_ref() {
            self.open_page();
        }
        if self.navigation.is_player_open() {
            self.load_lyrics(!was_open || self.navigation.is_lyrics_open());
        }
    }

    fn back(&mut self) {
        if self.sheet.is_some() {
            self.set_sheet(None);
            return;
        }
        let mut result = Back::Closed;
        self.navigate(|navigation| result = navigation.back());
        if result == Back::Leave {
            self.screen.leave();
        }
    }

    // --- Shared ----------------------------------------------------------------------------------

    fn notify(&mut self, notice: Notice) {
        self.notices += 1;
        self.notice = Some(NoticeView { id: self.notices, notice });
        self.touch(&[Region::Notice]);
    }

    fn user(&self) -> Option<&UserId> {
        match &self.account {
            AccountState::SignedIn(user) => Some(&user.id),
            _ => None,
        }
    }

    const fn is_signed_in(&self) -> bool {
        matches!(self.account, AccountState::SignedIn(_))
    }

    /// Finds an item from its address, among everything the user can see. They only act on that.
    fn find(&self, uri: &MediaUri) -> Option<MediaItem> {
        let in_home = || {
            let mut items = self.home.page.sections.iter().flat_map(|section| &section.items);
            items.find(|item| item.uri() == *uri).map(home_item)
        };
        let in_queue = || {
            let mut entries = self.playback.current.iter().chain(self.playback.upcoming.iter());
            let entry = entries.find(|entry| entry.track.uri() == *uri);
            entry.map(|entry| MediaItem::from((*entry.track).clone()))
        };
        self.page
            .as_ref()
            .and_then(|page| page.find(uri))
            .or_else(|| self.library.find(uri))
            .or_else(|| self.search.find(uri))
            .or_else(in_home)
            .or_else(in_queue)
    }

    fn is_saved(&self, uri: &MediaUri) -> bool {
        let saved = self.cases.library.liked(std::slice::from_ref(uri));
        saved.is_ok_and(|saved| saved.first() == Some(&true))
    }
}
