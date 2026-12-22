use super::*;
use crate::ports::MediaCommand;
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
    assert_eq!((shown.playing, shown.shuffle, shown.repeat), (false, false, RepeatMode::All));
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
fn stop_removes_it_until_the_music_is_back() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.handle(MediaCommand::Stop);
    assert_eq!((rig.session.shown(), rig.status()), (None, PlaybackStatus::Paused));
    rig.player.seek(secs(10));
    assert_eq!(rig.session.shown(), None);
    rig.player.toggle();
    assert!(rig.session.shown().is_some_and(|shown| shown.playing));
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
