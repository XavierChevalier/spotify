use std::{sync::atomic::Ordering, time::Duration};

use sillon_application::{
    Notice,
    playback::PlaybackMode,
    ports::{NativeSession, PortError},
    testing::{NativeCall, sample},
};
use sillon_domain::{EqPreset, UserProfile};
use sillon_presentation::{Intent, OnboardingStep, Route, SettingChange, Tab};

use crate::harness::{App, CLIENT_ID, Outside, publish_album};

#[test]
fn a_client_id_is_checked_before_opening_the_browser() {
    let mut app = App::new();
    assert!(!app.screen().shell.signed_in);
    app.send(Intent::ClientIdChanged("not an id".into()));
    app.send(Intent::SignIn);
    assert!(!app.screen().onboarding.client_id_valid);
    assert!(app.outside.browser.opened().is_empty());

    app.send(Intent::ClientIdChanged(format!("  {CLIENT_ID}\n")));
    let onboarding = app.screen().onboarding;
    assert!(onboarding.client_id_valid);
    assert_eq!(&*onboarding.client_id, CLIENT_ID);
}

#[test]
fn signing_in_goes_through_the_browser_then_asks_where_to_play() {
    let mut app = App::new();
    app.send(Intent::ClientIdChanged(CLIENT_ID.into()));
    app.send(Intent::SignIn);
    assert_eq!(app.screen().onboarding.step, OnboardingStep::Authorizing);
    app.approve();
    assert_eq!(app.screen().onboarding.step, OnboardingStep::Playback);
    assert!(!app.screen().shell.signed_in);

    app.send(Intent::Change(SettingChange::Mode(PlaybackMode::Remote)));
    assert!(app.screen().shell.signed_in);
}

/// The user is in the browser, in front of the page that asks for their consent.
fn in_the_browser() -> App {
    let mut app = App::new();
    app.send(Intent::ClientIdChanged(CLIENT_ID.into()));
    app.send(Intent::SignIn);
    app.send(Intent::Paused);
    app
}

#[test]
fn a_browser_that_brings_nothing_back_can_be_asked_again() {
    let mut app = in_the_browser();
    app.wait(Duration::from_mins(5));
    app.send(Intent::Resumed);
    assert!(!app.screen().onboarding.unanswered, "the answer may be a moment behind the user");
    app.wait(Duration::from_secs(5));
    let onboarding = app.screen().onboarding;
    assert_eq!(onboarding.step, OnboardingStep::Authorizing);
    assert!(onboarding.unanswered);
    assert_eq!(app.controller.next_wakeup(), None, "said once, then the phone can sleep");

    app.send(Intent::SignIn);
    let onboarding = app.screen().onboarding;
    assert_eq!((onboarding.step, onboarding.unanswered), (OnboardingStep::Authorizing, false));
    let pages = app.outside.browser.opened();
    assert_eq!(pages.len(), 2);
    assert_ne!(pages[0], pages[1], "a new attempt");

    app.send(Intent::Paused);
    app.approve();
    app.send(Intent::Resumed);
    assert_eq!(app.screen().onboarding.step, OnboardingStep::Playback);
}

#[test]
fn an_answer_on_its_way_to_the_account_is_not_said_to_be_missing() {
    let mut app = in_the_browser();
    let redirect = app.outside.identity.approve(&app.outside.browser.current());
    assert!(app.outside.redirects.deliver(&redirect));
    // The network is slow: nothing of the sign-in goes further.
    app.send_only(Intent::Resumed);
    app.outside.clock.advance(Duration::from_mins(1));
    app.send_only(Intent::Tick);
    let onboarding = app.screen().onboarding;
    assert_eq!((onboarding.step, onboarding.unanswered), (OnboardingStep::Authorizing, false));

    app.settle();
    assert_eq!(app.screen().onboarding.step, OnboardingStep::Playback);
}

#[test]
fn going_back_to_the_browser_gives_it_time_again() {
    let mut app = in_the_browser();
    app.send(Intent::Resumed);
    app.wait(Duration::from_secs(5));
    assert!(app.screen().onboarding.unanswered);
    app.send(Intent::Paused);
    app.send(Intent::Resumed);
    assert!(!app.screen().onboarding.unanswered);

    app.send(Intent::Paused);
    app.wait(Duration::from_mins(1));
    app.send(Intent::Resumed);
    app.send(Intent::CancelSignIn);
    assert_eq!(app.screen().onboarding.step, OnboardingStep::ClientId);
    app.send(Intent::SignIn);
    app.wait(Duration::from_secs(5));
    assert!(!app.screen().onboarding.unanswered, "the browser is only opening");
}

#[test]
fn the_answer_to_an_older_page_does_not_end_the_wait() {
    let mut app = in_the_browser();
    let older = app.outside.browser.current();
    app.send(Intent::SignIn);
    app.outside.redirects.deliver(&app.outside.identity.approve(&older));
    app.send(Intent::Resumed);
    app.wait(Duration::from_secs(5));
    let onboarding = app.screen().onboarding;
    assert_eq!((onboarding.step, onboarding.unanswered), (OnboardingStep::Authorizing, true));
}

#[test]
fn a_failed_sign_in_explains_itself_on_the_same_page() {
    let mut app = App::new();
    app.outside.redirects.fail_with(Some(PortError::Offline));
    app.send(Intent::ClientIdChanged(CLIENT_ID.into()));
    app.send(Intent::SignIn);
    let screen = app.screen();
    assert_eq!(screen.onboarding.step, OnboardingStep::ClientId);
    assert_eq!(screen.onboarding.error, Some(PortError::Offline));
    assert_eq!(screen.notice, None, "said once");

    app.send(Intent::ClientIdChanged("0".into()));
    assert_eq!(app.screen().onboarding.error, None);
}

#[test]
fn the_session_and_the_library_are_there_at_the_next_start() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a b"));
    let app = App::signed_in(outside).restart();
    let screen = app.screen();
    assert!(screen.first_shell.unwrap().signed_in, "the sign-in page does not flash");
    assert!(screen.shell.signed_in);
    assert_eq!(screen.library.items.len(), 1);
}

#[test]
fn in_app_playback_survives_a_restart_without_asking_again() {
    let app = App::in_app(Outside::default());
    assert!(app.screen().shell.signed_in);
    let pages = app.outside.browser.opened().len();
    let mut app = app.restart();
    assert_eq!(app.outside.browser.opened().len(), pages);
    publish_album(&app.outside, "x", "a");
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    assert_eq!(app.engine.track(), "a");
}

#[test]
fn a_song_chosen_before_the_in_app_session_opens_waits_for_it() {
    let outside = App::in_app(Outside::default()).outside;
    outside.speakers.add_device(sample::device("kitchen"));
    publish_album(&outside, "x", "a");
    outside.native.disconnect();
    outside.native.script.fail(NativeCall::Connect, PortError::Offline);
    let mut app = App::start(outside);
    assert!(!app.outside.native.is_connected());
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    assert_eq!(app.engine.track(), "a");
    assert!(!app.outside.speakers.track().1, "the music was not sent elsewhere meanwhile");
}

#[test]
fn in_app_playback_authorized_behind_the_browser_starts_on_the_way_back() {
    let mut app = App::start(Outside::default());
    app.sign_in();
    app.send(Intent::EnableInAppPlayback);
    app.send(Intent::Paused);
    app.approve();
    assert!(!app.outside.native.is_connected());
    app.send(Intent::Resumed);
    assert!(app.outside.native.is_connected());
}

#[test]
fn signing_out_stops_the_device_and_reports_nothing() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    assert!(app.outside.speakers.track().1);

    app.send(Intent::SignOut);
    assert!(!app.outside.speakers.track().1);
    let screen = app.screen();
    assert!(!screen.shell.signed_in);
    assert_eq!((screen.onboarding.error, screen.notice), (None, None));
}

#[test]
fn signing_out_works_without_network() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    app.outside.speakers.set_outage(Some(PortError::Offline));
    app.send(Intent::SignOut);
    let screen = app.screen();
    assert!(!screen.shell.signed_in);
    assert_eq!(screen.onboarding.error, None);
}

#[test]
fn signing_out_leaves_nothing_on_screen() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a"));
    publish_album(&outside, "x", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    app.send(Intent::SelectTab(Tab::Library));
    assert!(app.screen().player.visible);

    app.send(Intent::SignOut);
    let screen = app.screen();
    assert!(!screen.shell.signed_in);
    assert_eq!((screen.shell.tab, screen.shell.depth), (Tab::Listen, 0));
    assert!(!screen.player.visible);
    assert!(screen.library.items.is_empty() && screen.home.sections.is_empty());
    assert_eq!(&*screen.home.user_name, "");
}

#[test]
fn someone_else_never_finds_what_the_previous_user_left() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    app.send(Intent::QueryChanged("marées".into()));
    app.send(Intent::SubmitQuery);

    app.outside.lose_secrets();
    let mut app = app.restart();
    assert!(!app.screen().shell.signed_in);
    app.outside.account.set_profile(UserProfile { id: "someone".into(), ..sample::user() });
    app.sign_in();
    app.send(Intent::Change(SettingChange::Mode(PlaybackMode::Remote)));
    let screen = app.screen();
    assert!(screen.shell.signed_in);
    assert!(screen.search.recent.is_empty());
    assert!(!screen.player.visible);
}

#[test]
fn settings_apply_at_once_and_are_kept() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::Change(SettingChange::Mono(true)));
    app.send(Intent::Change(SettingChange::EqualizerPreset(EqPreset::Bass)));
    app.send(Intent::Change(SettingChange::CacheLimitMb(64)));
    assert!(app.engine.settings().unwrap().mono);

    let app = app.restart();
    let settings = app.screen().settings.unwrap();
    assert!(settings.mono);
    assert_eq!((settings.preset, settings.cache_limit_mb), (Some(EqPreset::Bass), 64));
    assert!(app.engine.settings().unwrap().mono, "applied before any music plays");
    assert_eq!(app.outside.host.cache_limit.load(Ordering::SeqCst), 64);
}

#[test]
fn moving_one_band_leaves_the_preset() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::Change(SettingChange::EqualizerPreset(EqPreset::Bass)));
    app.send(Intent::Change(SettingChange::EqualizerBand { band: 6, gain_db: -7.0 }));
    let settings = app.screen().settings.unwrap();
    assert_eq!(settings.preset, None);
    assert!((settings.equalizer.gains_db()[6] + 7.0).abs() < f32::EPSILON);
}

#[test]
fn clearing_the_cache_says_so() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::Change(SettingChange::ClearCache));
    assert_eq!(app.outside.host.cleared.load(Ordering::SeqCst), 1);
    assert_eq!(app.screen().notice.unwrap().notice, Notice::CacheCleared);
    app.send(Intent::DismissNotice);
    assert_eq!(app.screen().notice, None);
}
