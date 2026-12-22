//! Gestures to intents. Every callback of `state.slint` is connected here.

use std::{rc::Rc, time::Duration};

use sillon_application::playback::PlaybackMode;
use sillon_domain::{DeviceId, EntryId, MediaUri};
use sillon_presentation::{Intent, ItemAction, Route, SettingChange};
use slint::{Global, SharedString};

use crate::{
    Dispatch, convert,
    generated::{
        AppWindow, Collection, Items, Library, Lyrics, Notice, Onboarding, Player, Queue, Search,
        Settings, Sheet, Shell,
    },
};

pub fn connect(window: &AppWindow, dispatch: &Dispatch) {
    shell(window, dispatch);
    items(window, dispatch);
    player(window, dispatch);
    queue_and_lyrics(window, dispatch);
    search(window, dispatch);
    library(window, dispatch);
    sheet(window, dispatch);
    onboarding(window, dispatch);
    settings(window, dispatch);
}

/// A callback without argument that sends always the same intent.
fn send(dispatch: &Dispatch, intent: Intent) -> impl Fn() + 'static + use<> {
    let dispatch = Rc::clone(dispatch);
    move || dispatch(intent.clone())
}

/// A callback whose argument makes the intent. `None`: the argument means nothing, ignore it.
fn map<A: 'static>(
    dispatch: &Dispatch,
    intent: impl Fn(A) -> Option<Intent> + 'static,
) -> impl Fn(A) + 'static {
    let dispatch = Rc::clone(dispatch);
    move |argument| {
        if let Some(intent) = intent(argument) {
            dispatch(intent);
        }
    }
}

fn uri(text: &SharedString) -> Option<MediaUri> {
    text.parse().ok()
}

fn entry(text: &SharedString) -> Option<EntryId> {
    text.parse().ok().map(EntryId)
}

fn index(value: i32) -> Option<usize> {
    value.try_into().ok()
}

/// Pages are opened with the address of what they show, or `sillon:` for those of the app.
fn route(address: &SharedString) -> Option<Route> {
    match address.as_str() {
        "sillon:liked" => Some(Route::LikedTracks),
        "sillon:settings" => Some(Route::Settings),
        "sillon:equalizer" => Some(Route::Equalizer),
        _ => match uri(address)? {
            MediaUri::Album(id) => Some(Route::Album(id)),
            MediaUri::Artist(id) => Some(Route::Artist(id)),
            MediaUri::Playlist(id) => Some(Route::Playlist(id)),
            MediaUri::Track(_) => None,
        },
    }
}

fn shell(window: &AppWindow, to: &Dispatch) {
    let shell = Shell::get(window);
    shell.on_select_tab(map(to, |tab| Some(Intent::SelectTab(convert::tab(tab)))));
    shell.on_back(send(to, Intent::Back));
    shell.on_set_player_open(map(to, |open| Some(Intent::SetPlayerOpen(open))));
    shell.on_set_queue_open(map(to, |open| Some(Intent::SetQueueOpen(open))));
    shell.on_set_lyrics_open(map(to, |open| Some(Intent::SetLyricsOpen(open))));
    Notice::get(window).on_dismiss(send(to, Intent::DismissNotice));
}

fn items(window: &AppWindow, to: &Dispatch) {
    let items = Items::get(window);
    // A track shown as a card has no page: tapping it plays it.
    items.on_open(map(to, |address: SharedString| {
        route(&address)
            .map(Intent::Open)
            .or_else(|| uri(&address).map(|uri| Intent::PlayAll { uri: Some(uri), shuffled: None }))
    }));
    items.on_show_actions(map(to, |text| uri(&text).map(Intent::ShowActions)));
    items.on_play_row(map(to, |row| index(row).map(Intent::PlayRow)));
    items.on_play_all({
        let dispatch = Rc::clone(to);
        move |text, shuffled| {
            dispatch(Intent::PlayAll { uri: uri(&text), shuffled: shuffled.then_some(true) });
        }
    });
    items.on_toggle_like(map(to, |text| uri(&text).map(Intent::ToggleLike)));
    items.on_enqueue(map(to, |text| uri(&text).map(Intent::Enqueue)));
    items.on_load_more(send(to, Intent::LoadMore));
    items.on_refresh(send(to, Intent::Refresh));
}

fn player(window: &AppWindow, to: &Dispatch) {
    let player = Player::get(window);
    player.on_toggle(send(to, Intent::TogglePlay));
    player.on_next(send(to, Intent::Next));
    player.on_previous(send(to, Intent::Previous));
    player.on_seek({
        let dispatch = Rc::clone(to);
        let window = slint::ComponentHandle::as_weak(window);
        move |fraction| {
            if let Some(window) = window.upgrade() {
                dispatch(Intent::SeekTo(at(&Player::get(&window), fraction)));
            }
        }
    });
    player.on_time_at({
        let window = slint::ComponentHandle::as_weak(window);
        move |fraction| {
            window
                .upgrade()
                .map(|window| convert::clock(at(&Player::get(&window), fraction)))
                .unwrap_or_default()
        }
    });
    player.on_toggle_shuffle(send(to, Intent::ToggleShuffle));
    player.on_cycle_repeat(send(to, Intent::CycleRepeat));
    player.on_show_devices(send(to, Intent::ShowDevices));
    player.on_show_sleep_timer(send(to, Intent::ShowSleepTimer));
}

fn at(player: &Player<'_>, fraction: f32) -> Duration {
    let length = Duration::from_millis(player.get_length().try_into().unwrap_or(0));
    length.mul_f32(fraction.clamp(0.0, 1.0))
}

fn queue_and_lyrics(window: &AppWindow, to: &Dispatch) {
    let queue = Queue::get(window);
    queue.on_jump(map(to, |text| entry(&text).map(Intent::QueueJump)));
    queue.on_remove(map(to, |text| entry(&text).map(Intent::QueueRemove)));
    queue.on_move({
        let dispatch = Rc::clone(to);
        move |text, position| {
            if let (Some(entry), Some(to)) = (entry(&text), index(position)) {
                dispatch(Intent::QueueMove { entry, to });
            }
        }
    });
    queue.on_clear(send(to, Intent::QueueClear));

    let lyrics = Lyrics::get(window);
    lyrics.on_seek_line({
        let dispatch = Rc::clone(to);
        let window = slint::ComponentHandle::as_weak(window);
        move |line| {
            let Some(window) = window.upgrade() else { return };
            let starts = Lyrics::get(&window).get_starts();
            if let Some(start) = index(line).and_then(|line| slint::Model::row_data(&starts, line))
            {
                dispatch(Intent::SeekTo(Duration::from_millis(start.try_into().unwrap_or(0))));
            }
        }
    });
}

fn search(window: &AppWindow, to: &Dispatch) {
    let search = Search::get(window);
    search.on_query_changed(map(to, |text: SharedString| Some(Intent::QueryChanged(text.into()))));
    search.on_submit(send(to, Intent::SubmitQuery));
    search.on_set_filter(map(to, |filter| {
        Some(Intent::SetSearchFilter(convert::search_filter(filter)))
    }));
    search.on_recent_tapped(map(to, |row| index(row).map(Intent::RecentSearchTapped)));
    search.on_recent_removed(map(to, |row| index(row).map(Intent::RecentSearchRemoved)));
    search.on_clear_recent(send(to, Intent::ClearRecentSearches));
}

fn library(window: &AppWindow, to: &Dispatch) {
    let library = Library::get(window);
    library.on_set_filter(map(to, |filter| {
        Some(Intent::SetLibraryFilter(convert::library_filter(filter)))
    }));
    library.on_set_sort(map(to, |sort| Some(Intent::SetLibrarySort(convert::library_sort(sort)))));
    library.on_set_grid(map(to, |grid| Some(Intent::SetLibraryGrid(grid))));
    library
        .on_query_changed(map(to, |text: SharedString| Some(Intent::FilterLibrary(text.into()))));
    library.on_create_playlist(send(to, Intent::ShowCreatePlaylist));
    Collection::get(window)
        .on_filter_changed(map(to, |text: SharedString| Some(Intent::FilterPage(text.into()))));
}

fn sheet(window: &AppWindow, to: &Dispatch) {
    let sheet = Sheet::get(window);
    sheet.on_close(send(to, Intent::CloseSheet));
    sheet.on_act(map(to, |action| Some(Intent::Act(convert::item_action(action)))));
    sheet.on_add_to(map(to, |text| uri(&text).map(|uri| Intent::Act(ItemAction::AddTo(uri)))));
    sheet.on_new_playlist_with_track(send(to, Intent::Act(ItemAction::NewPlaylistWithTrack)));
    sheet.on_confirm_delete(send(to, Intent::Act(ItemAction::ConfirmDeletePlaylist)));
    sheet.on_save_playlist({
        let dispatch = Rc::clone(to);
        let window = slint::ComponentHandle::as_weak(window);
        move |name, description| {
            let Some(window) = window.upgrade() else { return };
            dispatch(if Sheet::get(&window).get_creating() {
                Intent::CreatePlaylist { name: name.into(), description: description.into() }
            } else {
                Intent::RenamePlaylist { name: name.into(), description: description.into() }
            });
        }
    });
    sheet.on_set_sleep_timer(map(to, |minutes: i32| {
        // Negative: off. Zero: at the end of the track.
        let timer = u64::try_from(minutes).ok().map(|minutes| Duration::from_secs(60 * minutes));
        Some(Intent::SetSleepTimer(timer))
    }));
    sheet.on_play_here(send(to, Intent::PlayHere));
    sheet.on_select_device(map(to, |id: SharedString| {
        Some(Intent::SelectDevice(DeviceId::new(id.as_str())))
    }));
}

fn onboarding(window: &AppWindow, to: &Dispatch) {
    let onboarding = Onboarding::get(window);
    onboarding
        .on_client_id_changed(map(to, |id: SharedString| Some(Intent::ClientIdChanged(id.into()))));
    onboarding.on_open_dashboard(send(to, Intent::OpenDeveloperDashboard));
    onboarding.on_sign_in(send(to, Intent::SignIn));
    onboarding.on_cancel(send(to, Intent::CancelSignIn));
    onboarding.on_enable_in_app(send(to, Intent::EnableInAppPlayback));
    onboarding.on_skip_in_app(send(to, Intent::Change(SettingChange::Mode(PlaybackMode::Remote))));
}

fn settings(window: &AppWindow, to: &Dispatch) {
    let settings = Settings::get(window);
    let change = |make: SettingChange| Some(Intent::Change(make));
    settings.on_set_mode(map(to, move |mode| change(SettingChange::Mode(convert::mode(mode)))));
    settings.on_enable_in_app(send(to, Intent::EnableInAppPlayback));
    settings.on_set_quality(map(to, move |quality| {
        change(SettingChange::Quality(convert::quality(quality)))
    }));
    settings.on_set_crossfade(map(to, move |seconds: i32| {
        change(SettingChange::Crossfade(Duration::from_secs(seconds.try_into().unwrap_or(0))))
    }));
    settings.on_set_normalize(map(to, move |on| change(SettingChange::Normalize(on))));
    settings.on_set_mono(map(to, move |on| change(SettingChange::Mono(on))));
    settings.on_set_autoplay(map(to, move |on| change(SettingChange::Autoplay(on))));
    settings.on_set_band({
        let dispatch = Rc::clone(to);
        move |band, gain_db| {
            if let Some(band) = index(band) {
                dispatch(Intent::Change(SettingChange::EqualizerBand { band, gain_db }));
            }
        }
    });
    settings.on_set_preset(map(to, move |preset| {
        convert::preset(preset).and_then(|preset| change(SettingChange::EqualizerPreset(preset)))
    }));
    settings.on_set_language(map(to, move |language| {
        change(SettingChange::Language(convert::language(language)))
    }));
    settings.on_set_cache_limit(map(to, move |megabytes: i32| {
        megabytes.try_into().ok().and_then(|limit| change(SettingChange::CacheLimitMb(limit)))
    }));
    settings.on_clear_cache(send(to, Intent::Change(SettingChange::ClearCache)));
    settings.on_sign_out(send(to, Intent::SignOut));
}
