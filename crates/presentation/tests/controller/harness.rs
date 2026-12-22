use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};

use parking_lot::Mutex;
use sillon_application::{
    AppEvent, EventSink,
    account::{Account, AccountPorts, AccountTokens, PreferencesStore, TokenPorts},
    library::{
        Browse, BrowsePorts, Home, HomePorts, Library, LibraryPorts, Pages, Playlists,
        PlaylistsPorts, Search, SearchPorts,
    },
    playback::{Player, PlayerPorts},
    ports::{AlbumDetail, PlaylistDetail},
    testing::{
        FakeBrowser, FakeCatalog, FakeClock, FakeEngine, FakeIdentity, FakeMediaSession,
        FakeNativeSession, FakePlayerApp, FakeRadio, FakeRedirects, FakeRemote, FakeRemoteLibrary,
        FixedEntropy, MemoryLibraryCache, MemoryPageCache, MemorySecrets, MemoryState, QueuedJobs,
        sample,
    },
};
use sillon_domain::{Album, Playlist, Track};
use sillon_presentation::{
    ArtistView, CollectionView, Controller, HomeView, Host, Intent, LibraryView, LyricsView,
    Message, NoticeView, OnboardingView, PlayerView, QueueView, SearchView, SettingsView,
    SheetView, ShellView, UseCases, View, ViewUpdate,
};

pub const CLIENT_ID: &str = "0123456789abcdef0123456789ABCDEF";

/// The latest state of every part of the screen.
#[derive(Default)]
pub struct Display(Mutex<Shown>);

#[derive(Clone, Default)]
pub struct Shown {
    pub shell: ShellView,
    /// What the user sees when the window opens.
    pub first_shell: Option<ShellView>,
    pub onboarding: OnboardingView,
    pub home: HomeView,
    pub search: SearchView,
    pub library: LibraryView,
    pub collection: CollectionView,
    pub artist: ArtistView,
    pub player: PlayerView,
    pub queue: QueueView,
    pub lyrics: LyricsView,
    pub devices: sillon_presentation::DevicesView,
    pub sheet: Option<SheetView>,
    pub settings: Option<SettingsView>,
    pub notice: Option<NoticeView>,
    pub left: usize,
    pub updates: usize,
}

impl View for Display {
    fn update(&self, update: ViewUpdate) {
        let shown = &mut *self.0.lock();
        shown.updates += 1;
        match update {
            ViewUpdate::Shell(view) => {
                shown.first_shell.get_or_insert_with(|| view.clone());
                shown.shell = view;
            }
            ViewUpdate::Onboarding(view) => shown.onboarding = view,
            ViewUpdate::Home(view) => shown.home = view,
            ViewUpdate::Search(view) => shown.search = view,
            ViewUpdate::Library(view) => shown.library = view,
            ViewUpdate::Collection(view) => shown.collection = view,
            ViewUpdate::Artist(view) => shown.artist = view,
            ViewUpdate::Player(view) => shown.player = view,
            ViewUpdate::Queue(view) => shown.queue = view,
            ViewUpdate::Lyrics(view) => shown.lyrics = view,
            ViewUpdate::Devices(view) => shown.devices = view,
            ViewUpdate::Sheet(view) => shown.sheet = view,
            ViewUpdate::Settings(view) => shown.settings = Some(view),
            ViewUpdate::Notice(view) => shown.notice = view,
            ViewUpdate::LeaveApp => shown.left += 1,
        }
    }
}

#[derive(Default)]
pub struct FakeHost {
    pub cache_limit: AtomicU32,
    pub cleared: AtomicUsize,
}

impl Host for FakeHost {
    fn local_hour(&self) -> u8 {
        9
    }

    fn set_cache_limit(&self, megabytes: u32) {
        self.cache_limit.store(megabytes, Ordering::SeqCst);
    }

    fn clear_caches(&self) {
        self.cleared.fetch_add(1, Ordering::SeqCst);
    }
}

/// What survives when the app is closed, and the world around it.
pub struct Outside {
    pub clock: Arc<FakeClock>,
    pub identity: FakeIdentity,
    pub redirects: Arc<FakeRedirects>,
    pub browser: Arc<FakeBrowser>,
    pub native: Arc<FakeNativeSession>,
    pub account: Arc<FakeRemoteLibrary>,
    pub catalog: Arc<FakeCatalog>,
    pub speakers: Arc<FakeRemote>,
    pub media_session: Arc<FakeMediaSession>,
    pub host: Arc<FakeHost>,
    secrets: Arc<MemorySecrets>,
    state: Arc<MemoryState>,
    library: Arc<MemoryLibraryCache>,
    pages: Arc<MemoryPageCache>,
}

impl Outside {
    /// The keystore of the phone was reset: what it kept cannot be read any more.
    pub fn lose_secrets(&mut self) {
        self.secrets = Arc::default();
    }
}

impl Default for Outside {
    fn default() -> Self {
        let clock = Arc::new(FakeClock::default());
        Self {
            identity: FakeIdentity::default(),
            redirects: Arc::default(),
            browser: Arc::default(),
            native: Arc::default(),
            account: Arc::default(),
            catalog: Arc::default(),
            speakers: Arc::new(FakeRemote::new(clock.clone())),
            media_session: Arc::default(),
            host: Arc::default(),
            secrets: Arc::default(),
            state: Arc::default(),
            library: Arc::default(),
            pages: Arc::default(),
            clock,
        }
    }
}

/// One run of the app. Nothing happens behind the back of the test: messages and jobs wait until
/// [`settle`](Self::settle).
pub struct App {
    pub outside: Outside,
    pub engine: Arc<FakeEngine>,
    pub controller: Controller,
    display: Arc<Display>,
    jobs: Arc<QueuedJobs>,
    mailbox: Arc<Mutex<VecDeque<Message>>>,
}

impl App {
    pub fn start(outside: Outside) -> Self {
        let mailbox: Arc<Mutex<VecDeque<Message>>> = Arc::default();
        let inbox = mailbox.clone();
        let post: sillon_presentation::Post = Arc::new(move |it| inbox.lock().push_back(it));
        let events: EventSink = {
            let post = post.clone();
            Arc::new(move |event: AppEvent| post(event.into()))
        };
        let jobs = Arc::new(QueuedJobs::default());
        let entropy = Arc::new(FixedEntropy::default());
        let engine = Arc::new(FakeEngine::default());

        let tokens = AccountTokens::new(TokenPorts {
            identity: Arc::new(outside.identity.clone()),
            secrets: outside.secrets.clone(),
            state: outside.state.clone(),
            clock: outside.clock.clone(),
            events: events.clone(),
        });
        outside.account.require_tokens(tokens.clone());
        outside.speakers.require_tokens(tokens.clone());
        let library = Library::new(LibraryPorts {
            remote: outside.account.clone(),
            cache: outside.library.clone(),
            clock: outside.clock.clone(),
            jobs: jobs.clone(),
            events: events.clone(),
        });
        let pages = Pages::new(outside.pages.clone(), outside.clock.clone());
        let player = Player::new(PlayerPorts {
            clock: outside.clock.clone(),
            entropy: entropy.clone(),
            jobs: jobs.clone(),
            engine: engine.clone(),
            remote: outside.speakers.clone(),
            radio: Arc::new(FakeRadio::suggesting(sample::tracks("similar"))),
            store: outside.state.clone(),
            media_session: outside.media_session.clone(),
            launcher: Arc::new(FakePlayerApp::missing()),
            events: events.clone(),
        });
        engine.connect({
            let player = player.clone();
            Arc::new(move |event| player.on_engine_event(event))
        });
        let cases = UseCases {
            account: Account::new(AccountPorts {
                tokens,
                redirects: outside.redirects.clone(),
                browser: outside.browser.clone(),
                native: outside.native.clone(),
                remote: outside.account.clone(),
                library: library.clone(),
                pages: pages.clone(),
                entropy,
                jobs: jobs.clone(),
            }),
            preferences: Arc::new(PreferencesStore::load(outside.state.clone())),
            playlists: Playlists::new(PlaylistsPorts {
                editor: outside.account.clone(),
                library: library.clone(),
                pages: pages.clone(),
                jobs: jobs.clone(),
                events,
            }),
            browse: Browse::new(BrowsePorts {
                catalog: outside.catalog.clone(),
                insights: outside.catalog.clone(),
                lyrics: outside.catalog.clone(),
                hidden_playlists: None,
                library: library.clone(),
                pages: pages.clone(),
                jobs: jobs.clone(),
            }),
            search: Search::new(SearchPorts {
                catalog: outside.catalog.clone(),
                library: library.clone(),
                state: outside.state.clone(),
                jobs: jobs.clone(),
            }),
            home: Home::new(HomePorts {
                history: outside.account.clone(),
                library: library.clone(),
                pages,
                state: outside.state.clone(),
                clock: outside.clock.clone(),
                jobs: jobs.clone(),
            }),
            library,
            player,
            native: outside.native.clone(),
            engine: engine.clone(),
            browser: outside.browser.clone(),
            clock: outside.clock.clone(),
            host: outside.host.clone(),
        };
        let display = Arc::new(Display::default());
        let mut app = Self {
            controller: Controller::new(cases, display.clone(), post),
            outside,
            engine,
            display,
            jobs,
            mailbox,
        };
        app.controller.start();
        // The system does not wait for what the use cases have to say.
        app.controller.handle(Intent::Resumed);
        app.settle();
        app
    }

    pub fn new() -> Self {
        Self::start(Outside::default())
    }

    /// Signed in, on a phone where music plays on a speaker.
    pub fn signed_in(outside: Outside) -> Self {
        outside.speakers.add_device(sample::device("kitchen"));
        let mut app = Self::start(outside);
        app.sign_in();
        app.send(Intent::Change(sillon_presentation::SettingChange::Mode(
            sillon_application::playback::PlaybackMode::Remote,
        )));
        app
    }

    /// Signed in, playing inside Sillon.
    pub fn in_app(outside: Outside) -> Self {
        let mut app = Self::start(outside);
        app.sign_in();
        app.send(Intent::EnableInAppPlayback);
        app.approve();
        app
    }

    pub fn sign_in(&mut self) {
        self.send(Intent::ClientIdChanged(CLIENT_ID.into()));
        self.send(Intent::SignIn);
        self.approve();
    }

    /// The user accepts on the page the browser shows.
    pub fn approve(&mut self) {
        let redirect = self.outside.identity.approve(&self.outside.browser.current());
        assert!(self.outside.redirects.deliver(&redirect), "nobody waits for the browser");
        self.settle();
    }

    /// The process is killed, then the app opened again.
    pub fn restart(self) -> Self {
        Self::start(self.outside)
    }

    pub fn send(&mut self, intent: Intent) {
        self.controller.handle(intent);
        self.settle();
    }

    /// Sends an intent and lets nothing else happen.
    pub fn send_only(&mut self, intent: Intent) {
        self.controller.handle(intent);
        self.deliver();
    }

    /// Time passes; the controller wakes up when it asked to.
    pub fn wait(&mut self, time: Duration) {
        let mut left = time;
        while let Some(pause) = self.controller.next_wakeup().filter(|pause| *pause <= left) {
            // A wake-up asked for "now" must not stop the clock.
            let pause = pause.max(Duration::from_millis(1));
            self.outside.clock.advance(pause);
            left = left.saturating_sub(pause);
            self.send(Intent::Tick);
        }
        self.outside.clock.advance(left);
    }

    fn deliver(&mut self) {
        while let Some(message) = { self.mailbox.lock().pop_front() } {
            self.controller.handle(message);
        }
    }

    /// Runs everything that was started, and what that starts.
    pub fn settle(&mut self) {
        loop {
            self.deliver();
            if !self.jobs.run_one() {
                break;
            }
        }
    }

    pub fn screen(&self) -> Shown {
        self.display.0.lock().clone()
    }

    pub fn sheet(&self) -> SheetView {
        self.screen().sheet.expect("no sheet is open")
    }
}

// --- Content ------------------------------------------------------------------------------------

/// An album in the catalog, with one track per word.
pub fn publish_album(outside: &Outside, id: &str, tracks: &str) -> Album {
    let album = sample::album(id);
    let tracks: Vec<Track> = sample::tracks(tracks);
    outside.speakers.publish(album.uri(), &tracks);
    outside.catalog.add_album(AlbumDetail { album: album.clone(), tracks });
    album
}

/// A playlist of the user, in their library, with one track per word.
pub fn publish_playlist(outside: &Outside, id: &str, tracks: &str) -> Playlist {
    let tracks: Vec<Track> = sample::tracks(tracks);
    let mut playlist = sample::playlist(id);
    playlist.total_tracks = tracks.len() as u32;
    outside.speakers.publish(playlist.uri(), &tracks);
    outside.account.set_playlists(vec![playlist.clone()]);
    outside
        .catalog
        .add_playlist(PlaylistDetail { playlist: playlist.clone(), tracks: Some(tracks) });
    playlist
}

pub fn titles(rows: &[sillon_presentation::TrackRow]) -> Vec<&str> {
    rows.iter().map(|row| &*row.title).collect()
}
