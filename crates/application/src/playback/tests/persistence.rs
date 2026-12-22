use super::*;
use crate::{Output, playback::PlaybackMode, ports::StateStore, testing::QueuedJobs};
use sillon_domain::RepeatMode;

/// The app is started again on the same phone.
fn restart(rig: Rig) -> Rig {
    let again = Setup { store: rig.store, ..Setup::default() }.build();
    again.player.set_in_app_enabled(true);
    again.player.restore();
    again
}

#[test]
fn the_session_comes_back_paused_without_the_network() {
    let rig = Rig::in_app();
    rig.play("a b c", 1);
    rig.player.enqueue(sample::tracks("x"));
    rig.player.set_repeat(RepeatMode::All);
    rig.clock.advance(secs(42));
    rig.player.pause();

    let rig = restart(rig);
    assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Paused));
    assert_eq!((rig.position(), rig.upcoming().as_str()), (secs(42), "x c"));
    assert_eq!(rig.snapshot().context, Some(album()));
    assert_eq!(rig.snapshot().repeat, RepeatMode::All);
    assert_eq!(rig.snapshots().last(), Some(&rig.snapshot()));
    assert_eq!((rig.engine.load(), rig.remote.state_requests()), (None, 0));
    assert_eq!(rig.session.shown(), None, "no notification before something plays");

    rig.player.toggle();
    let load = rig.engine.load().unwrap();
    assert_eq!((load.track, load.position), ("b".into(), secs(42)));
}

#[test]
fn a_track_reached_since_the_queue_was_saved_is_found_again() {
    let rig = Rig::in_app();
    rig.play("a b c d", 0);
    rig.player.next();
    rig.player.next();
    let rig = restart(rig);
    assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("c", "d"));
}

#[test]
fn moving_along_a_context_does_not_write_the_queue_again() {
    let rig = Rig::in_app();
    rig.play("a b c d", 0);
    let queue = rig.store.load("playback.queue").unwrap();
    rig.player.next();
    assert_eq!(rig.store.load("playback.queue").unwrap(), queue);
    rig.player.enqueue(sample::tracks("x"));
    assert_ne!(rig.store.load("playback.queue").unwrap(), queue);
}

#[test]
fn tracks_added_by_hand_do_not_come_back_once_played() {
    let rig = Rig::in_app();
    rig.play("a b c", 0);
    rig.player.enqueue(sample::tracks("x"));
    rig.player.next();
    rig.player.next();
    let rig = restart(rig);
    assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "c"));
}

#[test]
fn a_start_that_failed_is_not_what_comes_back() {
    let rig = Rig::remote();
    rig.play("a b", 0);
    rig.remote.fail_next(PortError::Offline);
    rig.play("x y", 0);
    let rig = restart(rig);
    assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b"));
}

#[test]
fn the_position_is_saved_every_fifteen_seconds() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    let saved = || rig.store.load("playback.progress").unwrap();
    let first = saved();
    rig.wait(14);
    assert_eq!(saved(), first);
    rig.wait(1);
    assert_ne!(saved(), first);
    let rig = restart(rig);
    assert_eq!(rig.position(), secs(15));
}

#[test]
fn a_seek_while_paused_is_saved() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.pause();
    rig.player.seek(secs(99));
    assert_eq!(restart(rig).position(), secs(99));
}

#[test]
fn the_mode_comes_back() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_mode(PlaybackMode::Remote);
    let rig = restart(rig);
    assert_eq!(rig.player.mode(), PlaybackMode::Remote);
    assert!(matches!(rig.snapshot().output, Output::Remote(_)));
    assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
}

#[test]
fn a_session_restored_in_remote_mode_waits_for_the_user() {
    let rig = Rig::remote();
    rig.play("a b", 0);
    rig.wait(30);
    rig.player.pause();
    let again = Setup { store: rig.store, ..Setup::default() }.build();
    again.remote.add_device(sample::device("sp"));
    again.player.restore();
    again.wait(20);
    assert_eq!((again.current().as_str(), again.position()), ("a", secs(30)));
    again.player.toggle();
    assert_eq!(again.remote.track(), ("a".into(), true));
    again.player.seek(secs(60));
    assert_eq!(again.current(), "a");
}

#[test]
fn corrupted_values_are_ignored_and_deleted() {
    for (key, text) in [
        ("playback.queue", "{"),
        ("playback.queue", r#"{"entries":3}"#),
        ("playback.progress", "[]"),
    ] {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.player.pause();
        rig.store.save(key, text).unwrap();
        let rig = restart(rig);
        assert_ne!(rig.store.load(key).unwrap().as_deref(), Some(text), "{key}");
        let current = if key == "playback.queue" { "-" } else { "a" };
        assert_eq!((rig.current().as_str(), rig.notices()), (current, vec![]));
    }
}

#[test]
fn a_queue_that_breaks_its_own_rules_is_deleted() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    let text = rig.store.load("playback.queue").unwrap().unwrap();
    let broken = text.replace(r#""order":[0,1]"#, r#""order":[0,7]"#);
    assert_ne!(broken, text);
    rig.store.save("playback.queue", &broken).unwrap();
    let rig = restart(rig);
    assert_eq!((rig.current().as_str(), rig.store.load("playback.queue")), ("-", Ok(None)));
}

#[test]
fn a_broken_store_does_not_prevent_from_playing() {
    let rig = Rig::in_app();
    rig.store.fail_with(Some(PortError::Storage("disk full".into())));
    rig.play("a", 0);
    let rig = restart(rig);
    rig.play("b", 0);
    assert_eq!((rig.status(), rig.notices()), (PlaybackStatus::Playing, vec![]));
}

#[test]
fn what_the_user_started_before_the_session_was_read_wins() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_mode(PlaybackMode::Remote);
    let jobs = Arc::new(QueuedJobs::default());
    let again = Setup { store: rig.store, jobs: jobs.clone(), ..Setup::default() }.build();
    again.player.set_in_app_enabled(true);
    again.player.restore();
    again.player.set_mode(PlaybackMode::InApp);
    again.play("b", 0);
    jobs.run_all();
    assert_eq!((again.current().as_str(), again.player.mode()), ("b", PlaybackMode::InApp));
}

#[test]
fn saves_never_go_back_in_time() {
    let jobs = Arc::new(QueuedJobs::default());
    let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
    rig.player.set_in_app_enabled(true);
    rig.play("a z", 0);
    rig.play("b z", 0);
    rig.play("c z", 0);
    jobs.run_one();
    assert!(!jobs.run_one(), "one job is enough for what happened meanwhile");
    assert_eq!(restart(rig).current(), "c");
}

#[test]
fn signing_out_forgets_the_session() {
    let rig = Rig::in_app();
    rig.play("a b", 0);
    let rig = restart(rig);
    rig.player.resume();
    rig.player.reset();
    assert_eq!((rig.status(), rig.engine.load()), (PlaybackStatus::Idle, None));
    assert_eq!((rig.upcoming().as_str(), rig.session.shown()), ("", None));
    assert_eq!(restart(rig).status(), PlaybackStatus::Idle);
}
