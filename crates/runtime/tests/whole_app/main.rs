//! The whole app as it ships, but for its window, the sound card and the service: real threads,
//! real files, real HTTP. A handful of journeys; the details are tested in each crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod service;

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use parking_lot::{Condvar, Mutex};
use service::{ACCESS_TOKEN, REFRESH_TOKEN, Service};
use sillon_application::{
    playback::PlaybackMode,
    testing::{FakeBrowser, FakeMediaSession, FakePlayerApp, MemorySecrets},
};
use sillon_audio::output::MemoryOutput;
use sillon_presentation::{
    BusyState, CollectionView, Intent, LibraryItem, LibraryView, OnboardingStep, OnboardingView,
    PlayerView, Route, SettingChange, ShellView, View, ViewUpdate,
};
use sillon_runtime::{Core, Endpoints, Mailbox, Platform, Running, mailbox};
use tempfile::TempDir;

/// Only reached when something is broken.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Default)]
struct Shown {
    shell: Option<ShellView>,
    onboarding: OnboardingView,
    library: LibraryView,
    collection: CollectionView,
    player: PlayerView,
}

#[derive(Default)]
struct Display {
    shown: Mutex<Shown>,
    changed: Condvar,
}

impl View for Display {
    fn update(&self, update: ViewUpdate) {
        let mut shown = self.shown.lock();
        match update {
            ViewUpdate::Shell(view) => shown.shell = Some(view),
            ViewUpdate::Onboarding(view) => shown.onboarding = view,
            ViewUpdate::Library(view) => shown.library = view,
            ViewUpdate::Collection(view) => shown.collection = view,
            ViewUpdate::Player(view) => shown.player = view,
            _ => {}
        }
        self.changed.notify_all();
    }
}

/// What stays when the app is closed.
struct Phone {
    directory: TempDir,
    secrets: Arc<MemorySecrets>,
    browser: Arc<FakeBrowser>,
}

struct App {
    mailbox: Mailbox,
    display: Arc<Display>,
    _running: Running,
}

impl Phone {
    fn new() -> Self {
        Self {
            directory: TempDir::new().unwrap(),
            secrets: Arc::default(),
            browser: Arc::default(),
        }
    }

    fn open_app(&self, address: &str) -> App {
        let platform = Platform {
            files: self.directory.path().join("files"),
            cache: self.directory.path().join("cache"),
            secrets: self.secrets.clone(),
            browser: self.browser.clone(),
            player_app: Arc::new(FakePlayerApp::missing()),
            media_session: Box::new(|_| Arc::new(FakeMediaSession::default())),
            output: Box::new(MemoryOutput::new(44_100)),
            utc_offset_seconds: Arc::new(|| 0),
        };
        let endpoints = Endpoints { api: address.into(), accounts: address.into() };
        let (mailbox, inbox) = mailbox();
        let display = Arc::new(Display::default());
        let core = Core::open(platform, endpoints).unwrap();
        let running = core.launch(inbox, display.clone()).unwrap();
        App { mailbox, display, _running: running }
    }
}

impl App {
    fn wait_until(&self, what: &str, reached: impl Fn(&Shown) -> bool) -> Shown {
        let deadline = Instant::now() + PATIENCE;
        let mut shown = self.display.shown.lock();
        while !reached(&shown) {
            let late = self.display.changed.wait_until(&mut shown, deadline).timed_out();
            assert!(!late, "never seen: {what}");
        }
        shown.clone()
    }

    fn sign_in(&self, phone: &Phone) {
        self.mailbox.send(Intent::ClientIdChanged("0123456789abcdef0123456789abcdef".into()));
        self.mailbox.send(Intent::SignIn);
        let page = wait_for("the browser", || phone.browser.opened().last().cloned());
        let query: HashMap<_, _> =
            page.split(['?', '&']).filter_map(|pair| pair.split_once('=')).collect();
        let redirect = format!("sillon://callback/?code=code&state={}", query["state"]);
        assert!(self.mailbox.deliver_redirect(redirect));
        self.wait_until("where to play", |shown| shown.onboarding.step == OnboardingStep::Playback);
        self.mailbox.send(Intent::Change(SettingChange::Mode(PlaybackMode::Remote)));
        self.wait_until("signed in", |shown| signed_in(shown) == Some(true));
    }
}

fn signed_in(shown: &Shown) -> Option<bool> {
    shown.shell.as_ref().map(|shell| shell.signed_in)
}

fn wait_for<T>(what: &str, look: impl Fn() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn liked(count: u32) -> impl Fn(&Shown) -> bool {
    move |shown| shown.library.items.contains(&LibraryItem::LikedTracks { count })
}

/// Everything the app wrote, in one piece.
fn written(directory: &Path) -> Vec<u8> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(written(&path));
        } else {
            found.extend(fs::read(&path).unwrap());
        }
    }
    found
}

#[test]
fn from_the_first_start_to_the_music() {
    let service = Service::start(&["a", "b"]);
    let phone = Phone::new();
    let app = phone.open_app(&service.address());
    app.wait_until("the first page", |shown| signed_in(shown) == Some(false));
    app.sign_in(&phone);
    app.wait_until("the library", liked(2));

    app.mailbox.send(Intent::Open(Route::Album("x".into())));
    let album = app.wait_until("the album", |shown| {
        shown.collection.busy == BusyState::Ready && shown.collection.tracks.len() == 2
    });
    app.mailbox.send(Intent::PlayRow(1));
    app.wait_until("the player", |shown| &*shown.player.title == "Track x2");
    wait_for("the music", || (service.playing() == Some(("x2".into(), true))).then_some(()));

    app.mailbox.send(Intent::ToggleLike(album.collection.tracks[0].uri.clone()));
    wait_for("the like", || (service.liked() == ["x1", "a", "b"]).then_some(()));
    app.mailbox.send(Intent::TogglePlay);
    wait_for("silence", || (service.playing() == Some(("x2".into(), false))).then_some(()));
    assert_eq!(service.refused(), 0);
}

#[test]
fn the_library_is_there_without_network_after_a_restart() {
    let phone = Phone::new();
    let service = Service::start(&["a", "b", "c"]);
    let address = service.address();
    let app = phone.open_app(&address);
    app.sign_in(&phone);
    app.wait_until("the library", liked(3));
    drop(app);
    drop(service);

    let app = phone.open_app(&address);
    app.mailbox.send(Intent::Open(Route::LikedTracks));
    let shown = app.wait_until("the liked tracks", |shown| shown.collection.tracks.len() == 3);
    assert_eq!(signed_in(&shown), Some(true));
}

#[test]
fn no_token_is_ever_written_outside_the_secret_store() {
    let service = Service::start(&["a"]);
    let phone = Phone::new();
    let app = phone.open_app(&service.address());
    app.sign_in(&phone);
    app.wait_until("the library", liked(1));
    drop(app);

    let written = written(phone.directory.path());
    let contains = |text: &str| written.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(contains("Track a"), "the search looks at the right place");
    assert!(!contains(ACCESS_TOKEN) && !contains(REFRESH_TOKEN));
}

#[test]
fn signing_out_erases_what_was_known_of_the_account() {
    let service = Service::start(&["a"]);
    let phone = Phone::new();
    let app = phone.open_app(&service.address());
    app.sign_in(&phone);
    app.wait_until("the library", liked(1));
    app.mailbox.send(Intent::SignOut);
    app.wait_until("the first page", |shown| signed_in(shown) == Some(false));
    drop(app);

    let app = phone.open_app(&service.address());
    let shown = app.wait_until("the first page", |shown| signed_in(shown).is_some());
    assert_eq!(signed_in(&shown), Some(false));
    assert!(shown.library.items.is_empty());
}
