use super::*;
use crate::ports::{EngineEvent, MediaCommand, SessionActivity};
use sillon_domain::RepeatMode;

#[test]
fn shows_the_current_track() {
    let rig = Rig::in_app();
    assert_eq!(rig.session.shown(), None);
    rig.play("a b", 0);
    rig.player.set_repeat(RepeatMode::All);
    rig.clock.advance(secs(7));
    rig.player.pause();
    let shown = rig.session.shown().unwrap();
    assert_eq!((&*shown.title, &*shown.artist, &*shown.album), ("Track a", "Artist a", "Album a"));
    assert_eq!(shown.artwork_url.as_deref(), Some("https://img.test/a/640"));
    assert_eq!((shown.position, shown.duration), (secs(7), sample::TRACK_DURATION));
    assert_eq!((shown.shuffle, shown.repeat), (false, RepeatMode::All));
    assert_eq!(shown.activity, SessionActivity::Paused);
}

#[test]
fn obeys_the_buttons_of_the_system() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    rig.player.handle(MediaCommand::Next);
    assert_eq!(rig.current(), "b");
    rig.engine.start();
    rig.player.handle(MediaCommand::SeekTo(secs(2)));
    assert_eq!(rig.position(), secs(2));
    rig.player.handle(MediaCommand::Previous);
    assert_eq!(rig.current(), "a");
    rig.player.handle(MediaCommand::Pause);
    assert!(!rig.engine.is_playing());
    rig.player.handle(MediaCommand::TogglePlay);
    assert!(rig.engine.is_playing());
}

#[test]
fn belongs_to_the_sound_of_this_phone() {
    let rig = Rig::remote();
    rig.play("a b", 0);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
    assert_eq!(rig.activity(), None, "the device has its own");
    rig.player.set_in_app_enabled(true);
    rig.engine.start();
    assert_eq!(rig.activity(), Some(SessionActivity::Playing));
    rig.player.transfer("sp".into());
    assert_eq!((rig.status(), rig.activity()), (PlaybackStatus::Playing, None));
}

#[test]
fn asks_the_phone_to_stay_awake_while_music_is_on_its_way() {
    let rig = Rig::in_app();
    rig.player.play(album(), sample::tracks("a"), None, None);
    assert_eq!(rig.activity(), Some(SessionActivity::Loading));
    rig.engine.start();
    assert_eq!(rig.activity(), Some(SessionActivity::Playing));
    rig.engine.emit(EngineEvent::Buffering { entry: rig.entry("a") });
    assert_eq!(rig.activity(), Some(SessionActivity::Loading));
}

#[test]
fn tells_an_interruption_from_a_pause() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.handle(MediaCommand::FocusLostTransient);
    assert_eq!(rig.activity(), Some(SessionActivity::Interrupted));
    rig.player.pause();
    assert_eq!(rig.activity(), Some(SessionActivity::Paused), "it will not come back by itself");
    rig.player.resume();
    rig.player.handle(MediaCommand::FocusLostTransient);
    rig.player.handle(MediaCommand::FocusGained);
    assert_eq!(rig.activity(), Some(SessionActivity::Playing));
}

#[test]
fn stop_removes_it_until_the_music_is_back() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.handle(MediaCommand::Stop);
    assert_eq!((rig.session.shown(), rig.status()), (None, PlaybackStatus::Paused));
    rig.player.seek(secs(10));
    assert_eq!(rig.session.shown(), None);
    rig.player.toggle();
    assert_eq!(rig.activity(), Some(SessionActivity::Playing));
}

#[test]
fn knows_whether_the_track_is_liked() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    let liked = || rig.session.shown().unwrap().liked;
    rig.player.set_liked(&"a".into(), true);
    assert!(liked());
    rig.player.set_liked(&"b".into(), false);
    assert!(liked(), "about another track");
    rig.player.next();
    assert!(!liked());
    rig.player.previous();
    assert!(liked());
    rig.player.set_liked(&"a".into(), false);
    assert!(!liked());
}
