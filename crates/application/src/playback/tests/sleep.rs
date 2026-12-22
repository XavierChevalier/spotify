use super::*;
use crate::{
    playback::SleepTimer,
    ports::{EngineEvent, RemotePlayer},
};

/// Volume of the engine, in percent.
fn gain(rig: &Rig) -> u32 {
    (rig.engine.volume().unwrap() * 100.0).round() as u32
}

#[test]
fn playback_pauses_when_the_time_is_up() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_sleep_timer(Some(SleepTimer::After(secs(60))));
    assert_eq!(rig.snapshot().sleep_at, Some(secs(60)));
    rig.wait(59);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
    rig.wait(1);
    assert_eq!((rig.status(), rig.engine.is_playing()), (PlaybackStatus::Paused, false));
    assert_eq!(rig.snapshot().sleep_at, None);
}

#[test]
fn the_volume_fades_out_and_is_back_the_next_time() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_volume(50);
    rig.player.set_sleep_timer(Some(SleepTimer::After(secs(60))));
    rig.wait(50);
    assert_eq!(gain(&rig), 50);
    rig.wait(5);
    assert_eq!(gain(&rig), 25);
    assert_eq!(rig.snapshot().volume, Some(50), "the setting itself does not move");
    rig.wait(5);
    assert!(gain(&rig) < 10, "nothing louder while the sound stops");
    rig.player.resume();
    assert_eq!(gain(&rig), 50);
}

#[test]
fn cancelling_restores_the_volume() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_sleep_timer(Some(SleepTimer::After(secs(5))));
    rig.wait(2);
    assert!(gain(&rig) < 50);
    rig.player.set_sleep_timer(None);
    assert_eq!((gain(&rig), rig.snapshot().sleep_at), (100, None));
    rig.wait(60);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
}

#[test]
fn a_timer_that_ends_while_paused_does_not_affect_what_comes_later() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_sleep_timer(Some(SleepTimer::After(secs(5))));
    rig.player.pause();
    rig.wait(10);
    rig.player.resume();
    rig.wait(1);
    assert_eq!((rig.status(), rig.snapshot().sleep_at), (PlaybackStatus::Playing, None));
}

#[test]
fn the_end_of_the_track_stops_in_app_playback_on_the_next_one() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    rig.engine.need_next();
    rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
    assert_eq!(rig.snapshot().sleep_at, Some(sample::TRACK_DURATION));
    assert_eq!(rig.engine.next(), None, "what was prepared must not start");
    rig.engine.finish();
    assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Paused));
    assert_eq!(rig.engine.load(), None, "not a note of the next one");
    assert_eq!(rig.snapshot().sleep_at, None);
    rig.player.resume();
    assert_eq!(rig.engine.track(), "b");
}

#[test]
fn a_track_that_had_already_started_is_paused() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    rig.engine.need_next();
    let started = EngineEvent::Started { entry: rig.entry("b"), position: Duration::ZERO };
    rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
    rig.engine.emit(started);
    assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Paused));
}

#[test]
fn skipping_does_not_count_as_the_end_of_the_track() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
    rig.player.next();
    rig.engine.start();
    assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
}

#[test]
fn cancelling_the_end_of_track_lets_the_next_one_follow() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    rig.engine.need_next();
    rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
    rig.player.set_sleep_timer(None);
    assert_eq!(rig.engine.next(), Some("b".into()));
}

#[test]
fn a_paused_timer_at_the_end_of_the_track_is_not_an_event_every_second() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
    rig.player.pause();
    rig.snapshots();
    rig.wait(5);
    assert_eq!(rig.snapshots(), []);
}

mod remote {
    use super::*;

    #[test]
    fn the_device_is_paused_without_a_fade() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.player.set_sleep_timer(Some(SleepTimer::After(secs(20))));
        rig.wait(19);
        assert_eq!(rig.remote.track(), ("a".into(), true));
        assert_eq!(rig.snapshot().volume, Some(50));
        rig.wait(1);
        assert_eq!((rig.remote.track().1, rig.status()), (false, PlaybackStatus::Paused));
    }

    #[test]
    fn the_device_is_paused_at_the_end_of_the_track() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.player.seek(secs(170));
        rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
        rig.wait(8);
        assert!(rig.remote.track().1);
        rig.wait(5);
        assert_eq!(rig.remote.track(), ("a".into(), false));
        assert_eq!(rig.status(), PlaybackStatus::Paused);
    }

    #[test]
    fn a_device_that_went_on_is_paused_as_soon_as_it_is_seen() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.player.seek(secs(170));
        rig.wait(1);
        rig.player.set_sleep_timer(Some(SleepTimer::EndOfTrack));
        // No tick for a while: the system froze the app.
        rig.clock.advance(secs(6));
        rig.remote.next().unwrap();
        rig.wait(1);
        assert_eq!((rig.current().as_str(), rig.remote.track()), ("b", ("b".into(), false)));
        assert_eq!(rig.snapshot().sleep_at, None);
    }
}
