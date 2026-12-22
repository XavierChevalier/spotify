//! What each page looks like. One picture per page and per state that changes its layout.

use std::time::Duration;

use sillon_application::{Notice, PlaybackStatus, account::Language, ports::PortError};
use sillon_domain::EqualizerCurve;
use sillon_presentation::{
    BusyState, CollectionView, HomeView, LibraryView, NoticeView, OnboardingStep, OnboardingView,
    Route, SearchView, SheetView, ShellView, Tab, ViewUpdate,
};

use slint::LogicalPosition;

use crate::{content, stage::Stage};

type Test = fn(&mut Stage);

pub const ALL: &[(&str, Test)] = &[
    ("look_home", home),
    ("look_home_in_french", home_in_french),
    ("look_home_loading", home_loading),
    ("look_home_empty", home_empty),
    ("look_home_offline", home_offline),
    ("look_home_pulled", home_pulled),
    ("look_home_refreshing", home_refreshing),
    ("look_search", search),
    ("look_recent_searches", recent_searches),
    ("look_no_match", no_match),
    ("look_library_list", library_list),
    ("look_library_grid", library_grid),
    ("look_album", album),
    ("look_album_loading", album_loading),
    ("look_album_offline", album_offline),
    ("look_own_playlist", own_playlist),
    ("look_empty_playlist", empty_playlist),
    ("look_artist", artist),
    ("look_artist_loading", artist_loading),
    ("look_player", player),
    ("look_player_opening", player_opening),
    ("look_player_paused", player_paused),
    ("look_queue", queue),
    ("look_lyrics", lyrics),
    ("look_settings", settings),
    ("look_equalizer", equalizer),
    ("look_actions", actions),
    ("look_playlist_editor", playlist_editor),
    ("look_playlist_editor_with_keyboard", playlist_editor_with_keyboard),
    ("look_devices", devices),
    ("look_sleep_timer", sleep_timer),
    ("look_notice", notice),
    ("look_client_id", client_id),
    ("look_waiting_for_the_browser", waiting_for_the_browser),
    ("look_browser_without_answer", browser_without_answer),
    ("look_playback_choice", playback_choice),
];

pub fn shell() -> ShellView {
    ShellView { signed_in: true, ..ShellView::default() }
}

/// A page with music playing, as most of them are seen.
fn page(stage: &Stage, shell: ShellView, update: ViewUpdate, name: &str) {
    stage.draw(ViewUpdate::Player(content::player()));
    stage.draw(update);
    stage.draw(ViewUpdate::Shell(shell));
    stage.settle();
    stage.compare(name);
}

fn on(route: Route) -> ShellView {
    ShellView { page: Some(route), depth: 1, ..shell() }
}

fn tab(tab: Tab) -> ShellView {
    ShellView { tab, ..shell() }
}

fn home(stage: &mut Stage) {
    page(stage, shell(), ViewUpdate::Home(content::home()), "home");
}

fn home_in_french(stage: &mut Stage) {
    stage.draw(ViewUpdate::Settings(content::settings(Language::French)));
    page(stage, shell(), ViewUpdate::Home(content::home()), "home-french");
    stage.draw(ViewUpdate::Settings(content::settings(Language::English)));
}

fn home_loading(stage: &mut Stage) {
    let view = HomeView { busy: BusyState::Loading, hour: 20, ..HomeView::default() };
    page(stage, shell(), ViewUpdate::Home(view), "home-loading");
}

fn home_empty(stage: &mut Stage) {
    let view = HomeView { hour: 20, ..HomeView::default() };
    page(stage, shell(), ViewUpdate::Home(view), "home-empty");
}

fn home_offline(stage: &mut Stage) {
    let busy = BusyState::Failed(PortError::Offline);
    let view = HomeView { busy, hour: 20, ..HomeView::default() };
    page(stage, ShellView { offline: true, ..shell() }, ViewUpdate::Home(view), "home-offline");
}

/// Far enough to refresh, before the finger leaves.
fn home_pulled(stage: &mut Stage) {
    stage.draw(ViewUpdate::Player(content::player()));
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
    let start = LogicalPosition::new(300.0, 320.0);
    let end = LogicalPosition::new(300.0, 480.0);
    stage.slide(start, end, Duration::from_millis(600));
    stage.compare("home-pulled");
}

/// Without animations: how far the ring has turned depends on the time.
fn home_refreshing(stage: &mut Stage) {
    stage.ui().reduce_motion(true);
    stage.draw(ViewUpdate::Player(content::player()));
    let shell = ShellView { refreshing: true, ..shell() };
    page(stage, shell, ViewUpdate::Home(content::home()), "home-refreshing");
}

fn search(stage: &mut Stage) {
    page(stage, tab(Tab::Search), ViewUpdate::Search(content::search()), "search");
}

fn recent_searches(stage: &mut Stage) {
    let update = ViewUpdate::Search(content::recent_searches());
    page(stage, tab(Tab::Search), update, "search-recent");
}

fn no_match(stage: &mut Stage) {
    let view = SearchView { query: "xyz".into(), no_match: true, ..SearchView::default() };
    page(stage, tab(Tab::Search), ViewUpdate::Search(view), "search-no-match");
}

fn library_list(stage: &mut Stage) {
    page(stage, tab(Tab::Library), ViewUpdate::Library(content::library()), "library");
}

fn library_grid(stage: &mut Stage) {
    let view = LibraryView { grid: true, ..content::library() };
    page(stage, tab(Tab::Library), ViewUpdate::Library(view), "library-grid");
}

fn album(stage: &mut Stage) {
    let update = ViewUpdate::Collection(content::collection());
    page(stage, on(Route::Album("salins".into())), update, "album");
}

/// What is known of an album before its tracks come.
fn album_waiting(stage: &Stage, busy: BusyState, name: &str) {
    let view = CollectionView { busy, tracks: [].into(), ..content::collection() };
    page(stage, on(Route::Album("salins".into())), ViewUpdate::Collection(view), name);
}

fn album_loading(stage: &mut Stage) {
    album_waiting(stage, BusyState::Loading, "album-loading");
}

fn album_offline(stage: &mut Stage) {
    album_waiting(stage, BusyState::Failed(PortError::Offline), "album-offline");
}

fn own_playlist(stage: &mut Stage) {
    let update = ViewUpdate::Collection(content::own_playlist());
    page(stage, on(Route::Playlist("run".into())), update, "playlist");
}

fn empty_playlist(stage: &mut Stage) {
    let mut view = CollectionView { playing: false, ..content::own_playlist() };
    view.tracks = [].into();
    (view.header.track_count, view.header.total) = (0, Duration::ZERO);
    let shell = on(Route::Playlist("run".into()));
    page(stage, shell, ViewUpdate::Collection(view), "playlist-empty");
}

fn artist(stage: &mut Stage) {
    let update = ViewUpdate::Artist(content::artist_page());
    page(stage, on(Route::Artist("ondine".into())), update, "artist");
}

fn artist_loading(stage: &mut Stage) {
    let view = ViewUpdate::Artist(content::awaited_artist());
    page(stage, on(Route::Artist("ondine".into())), view, "artist-loading");
}

fn open_player() -> ShellView {
    ShellView { player_open: true, ..shell() }
}

fn player(stage: &mut Stage) {
    page(stage, open_player(), ViewUpdate::Home(content::home()), "player");
}

/// Halfway: the page fades behind, the mini player gives way.
fn player_opening(stage: &mut Stage) {
    stage.draw(ViewUpdate::Player(content::player()));
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
    stage.draw(ViewUpdate::Shell(open_player()));
    stage.wait(Duration::from_millis(96));
    stage.compare("player-opening");
}

fn player_paused(stage: &mut Stage) {
    let mut view = content::player();
    view.status = PlaybackStatus::Paused;
    view.liked = false;
    view.device = Some("Cuisine".into());
    view.sleep_minutes = Some(12);
    stage.draw(ViewUpdate::Player(view));
    stage.draw(ViewUpdate::Shell(open_player()));
    stage.settle();
    stage.compare("player-paused");
}

fn queue(stage: &mut Stage) {
    let shell = ShellView { queue_open: true, ..open_player() };
    page(stage, shell, ViewUpdate::Queue(content::queue()), "queue");
}

fn lyrics(stage: &mut Stage) {
    let shell = ShellView { lyrics_open: true, ..open_player() };
    page(stage, shell, ViewUpdate::Lyrics(content::lyrics()), "lyrics");
}

fn settings(stage: &mut Stage) {
    let update = ViewUpdate::Settings(content::settings(Language::English));
    page(stage, on(Route::Settings), update, "settings");
}

fn equalizer(stage: &mut Stage) {
    let mut view = content::settings(Language::English);
    view.equalizer = EqualizerCurve::new([5.0, 3.0, 0.0, -2.0, -1.0, 2.0, 4.0]);
    page(stage, on(Route::Equalizer), ViewUpdate::Settings(view), "equalizer");
}

fn sheet(stage: &Stage, view: SheetView, name: &str) {
    stage.draw(ViewUpdate::Library(content::library()));
    page(stage, tab(Tab::Library), ViewUpdate::Sheet(Some(view)), name);
}

fn actions(stage: &mut Stage) {
    sheet(stage, content::actions(), "sheet-actions");
}

fn editor() -> SheetView {
    SheetView::PlaylistEditor {
        name: "Pour courir tôt".into(),
        description: "Rien au-dessus de six heures.".into(),
        creating: false,
    }
}

fn playlist_editor(stage: &mut Stage) {
    sheet(stage, editor(), "sheet-editor");
}

/// The keyboard itself is drawn by the system: here is what stays above it.
fn playlist_editor_with_keyboard(stage: &mut Stage) {
    stage.open_keyboard(300.0);
    sheet(stage, editor(), "sheet-editor-keyboard");
}

fn devices(stage: &mut Stage) {
    stage.draw(ViewUpdate::Devices(content::devices()));
    sheet(stage, SheetView::Devices, "sheet-devices");
}

fn sleep_timer(stage: &mut Stage) {
    sheet(stage, SheetView::SleepTimer { active_minutes: None }, "sheet-sleep");
}

fn notice(stage: &mut Stage) {
    let notice = Notice::TrackUnavailable { title: "Estran".into() };
    let update = ViewUpdate::Notice(Some(NoticeView { id: 1, notice }));
    stage.draw(ViewUpdate::Player(content::player()));
    stage.draw(ViewUpdate::Library(content::library()));
    stage.draw(ViewUpdate::Shell(tab(Tab::Library)));
    stage.settle();
    stage.draw(update);
    stage.wait(Duration::from_secs(1));
    stage.compare("notice");
}

fn onboarding(stage: &Stage, view: OnboardingView, name: &str) {
    stage.draw(ViewUpdate::Onboarding(view));
    stage.draw(ViewUpdate::Shell(ShellView::default()));
    stage.settle();
    stage.compare(name);
}

fn client_id(stage: &mut Stage) {
    let view = OnboardingView {
        client_id: "not an identifier".into(),
        error: Some(PortError::Offline),
        ..OnboardingView::default()
    };
    onboarding(stage, view, "onboarding-client-id");
}

fn waiting_for_the_browser(stage: &mut Stage) {
    let view = OnboardingView { step: OnboardingStep::Authorizing, ..OnboardingView::default() };
    onboarding(stage, view, "onboarding-waiting");
}

fn browser_without_answer(stage: &mut Stage) {
    let view = OnboardingView {
        step: OnboardingStep::Authorizing,
        unanswered: true,
        ..OnboardingView::default()
    };
    onboarding(stage, view, "onboarding-unanswered");
}

fn playback_choice(stage: &mut Stage) {
    let view = OnboardingView { step: OnboardingStep::Playback, ..OnboardingView::default() };
    onboarding(stage, view, "onboarding-playback");
}
