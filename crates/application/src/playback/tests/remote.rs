use sillon_domain::{Device, DeviceKind, MediaUri, RepeatMode};

use super::*;
use crate::{
    Capabilities, Output,
    ports::{PlayRequest, RemotePlayer, RemoteState},
    testing::QueuedJobs,
};

/// A rig whose network only answers when told to.
fn slow_network() -> (Rig, Arc<QueuedJobs>) {
    let jobs = Arc::new(QueuedJobs::default());
    let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
    rig.remote.add_device(sample::device("sp"));
    (rig, jobs)
}

fn device_state(rig: &Rig) -> RemoteState {
    rig.remote.state().unwrap().expect("an active device")
}

/// Plays a single track.
fn request(track: &str) -> PlayRequest {
    PlayRequest {
        context: PlayContext::Tracks,
        tracks: vec![track.into()],
        start: None,
        position: Duration::ZERO,
    }
}

fn phone() -> Device {
    Device { kind: DeviceKind::Phone, active: false, ..sample::device("ph") }
}

mod commands {
    use super::*;

    #[test]
    fn play_starts_the_context_on_the_device() {
        let rig = Rig::remote();
        rig.play("a b c", 1);
        assert_eq!(rig.remote.track(), ("b".into(), true));
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
        assert_eq!((rig.upcoming().as_str(), rig.snapshot().context.clone()), ("c", Some(album())));
        assert!(rig.engine.load().is_none());
    }

    #[test]
    fn the_effect_of_a_command_shows_before_the_device_answers() {
        let (rig, jobs) = slow_network();
        rig.play("a b c", 0);
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Buffering));
        jobs.run_all();
        assert_eq!(rig.status(), PlaybackStatus::Playing);
        rig.wait(1);
        jobs.run_all();

        rig.clock.advance(secs(4));
        rig.player.pause();
        assert_eq!((rig.status(), rig.position()), (PlaybackStatus::Paused, secs(5)));
        rig.player.seek(secs(60));
        assert_eq!(rig.position(), secs(60));
        rig.player.set_shuffled(true);
        rig.player.set_repeat(RepeatMode::All);
        rig.player.set_volume(12);
        let snapshot = rig.snapshot();
        assert_eq!(
            (snapshot.shuffled, snapshot.repeat, snapshot.volume),
            (true, RepeatMode::All, Some(12))
        );

        jobs.run_all();
        let device = device_state(&rig);
        assert_eq!((device.playing, device.position), (false, secs(60)));
        assert_eq!((device.shuffle, device.repeat), (true, RepeatMode::All));
        assert_eq!(device.device.volume, Some(12));
    }

    #[test]
    fn next_and_previous_move_along_the_queue() {
        let rig = Rig::remote();
        rig.play("a b c", 0);
        rig.player.next();
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "c"));
        assert_eq!(rig.remote.track(), ("b".into(), true));
        rig.player.previous();
        assert_eq!((rig.current().as_str(), rig.remote.track().0.as_str()), ("a", "a"));
        rig.wait(5);
        rig.player.previous();
        assert_eq!((rig.position(), device_state(&rig).position), (Duration::ZERO, Duration::ZERO));
        assert_eq!(rig.current(), "a", "more than three seconds in: restarts");
    }

    #[test]
    fn tracks_added_by_hand_reach_the_device() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.notices();
        rig.player.enqueue(sample::tracks("x y"));
        assert_eq!(rig.notices(), [Notice::AddedToQueue { count: 2 }]);
        assert_eq!((rig.upcoming().as_str(), rig.snapshot().manual_len), ("x y b", 2));
        rig.wait(2);
        assert_eq!(rig.upcoming(), "x y b");
        rig.player.next();
        assert_eq!((rig.current().as_str(), rig.remote.track().0.as_str()), ("x", "x"));
    }

    #[test]
    fn choosing_the_shuffle_mode_applies_to_the_device() {
        let rig = Rig::remote();
        rig.player.play(album(), sample::tracks("a b c d"), Some(1), Some(true));
        assert!(rig.snapshot().shuffled && device_state(&rig).shuffle);
        assert_eq!(rig.current(), "b");
        rig.player.play(album(), sample::tracks("a b c d"), Some(0), None);
        assert!(device_state(&rig).shuffle, "`None` keeps the mode");
    }

    #[test]
    fn modes_chosen_before_the_first_start_apply_to_the_device() {
        let rig = Rig::remote();
        rig.player.set_repeat(RepeatMode::All);
        rig.player.set_shuffled(true);
        rig.play("a b", 0);
        let device = device_state(&rig);
        assert_eq!((device.repeat, device.shuffle), (RepeatMode::All, true));
    }

    #[test]
    fn a_context_whose_tracks_are_hidden_plays_as_a_whole() {
        let rig = Rig::remote();
        let context = PlayContext::Playlist("hidden".into());
        rig.remote.publish(MediaUri::Playlist("hidden".into()), &sample::tracks("s t"));
        rig.player.play(context.clone(), vec![], None, None);
        rig.wait(1);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("s", "t"));
        assert_eq!(rig.snapshot().context, Some(context));
    }

    #[test]
    fn nothing_to_play_is_reported() {
        let rig = Rig::remote();
        rig.player.play(PlayContext::Tracks, vec![], None, None);
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::NotFound)]);
        assert_eq!(rig.status(), PlaybackStatus::Idle);
    }

    #[test]
    fn the_queue_of_a_device_cannot_be_edited() {
        let rig = Rig::remote();
        rig.play("a b c", 0);
        assert_eq!(rig.snapshot().capabilities, Capabilities::default());
        rig.player.remove(rig.entry("b"));
        rig.player.jump_to(rig.entry("c"));
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b c"));
    }

    #[test]
    fn the_volume_is_only_offered_when_the_device_has_one() {
        let rig = Setup::default().build();
        rig.remote.add_device(Device { volume: None, ..sample::device("tv") });
        rig.play("a", 0);
        rig.wait(1);
        rig.player.set_volume(10);
        assert_eq!((rig.snapshot().volume, rig.notices()), (None, vec![]));
    }

    #[test]
    fn commands_are_sent_one_at_a_time_in_order() {
        let (rig, jobs) = slow_network();
        rig.play("a b c", 0);
        rig.player.pause();
        rig.player.next();
        jobs.run_one();
        assert_eq!(rig.remote.track(), ("a".into(), true));
        jobs.run_all();
        assert_eq!(rig.remote.track(), ("b".into(), true));
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
    }

    #[test]
    fn a_command_replaced_before_being_sent_is_not_sent() {
        let (rig, jobs) = slow_network();
        rig.play("a", 0);
        jobs.run_all();
        rig.wait(1);
        jobs.run_all();
        for step in 0..=60 {
            rig.player.set_volume(step);
            rig.player.seek(secs(step.into()));
        }
        let mut calls = 0;
        while jobs.run_one() {
            calls += 1;
        }
        assert!(calls <= 5, "{calls} calls for two gestures");
        let device = device_state(&rig);
        assert_eq!((device.device.volume, device.position), (Some(60), secs(60)));
    }

    #[test]
    fn a_failed_command_is_undone_and_reported() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.clock.advance(secs(10));
        rig.notices();
        rig.remote.fail_next(PortError::Offline);
        rig.player.pause();
        assert_eq!((rig.status(), rig.position()), (PlaybackStatus::Playing, secs(10)));
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::Offline)]);
    }

    #[test]
    fn a_failed_start_leaves_what_was_playing() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.remote.fail_next(PortError::Offline);
        rig.player.play(PlayContext::LikedTracks, sample::tracks("x y"), Some(0), None);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b"));
        assert_eq!(rig.snapshot().context, Some(album()));
    }

    #[test]
    fn what_was_asked_after_a_start_that_fails_is_forgotten() {
        let (rig, jobs) = slow_network();
        rig.play("a b", 0);
        jobs.run_all();
        rig.play("x y", 0);
        rig.player.next();
        rig.player.set_repeat(RepeatMode::One);
        rig.remote.fail_next(PortError::Offline);
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.snapshot().repeat), ("a", RepeatMode::Off));
        assert_eq!(
            (rig.remote.track().0.as_str(), device_state(&rig).repeat),
            ("a", RepeatMode::Off)
        );
    }
}

mod polling {
    use super::*;

    /// How many seconds pass before each of the next polls.
    fn intervals(rig: &Rig, polls: usize) -> Vec<u64> {
        let mut intervals = Vec::new();
        let mut elapsed = 0;
        while intervals.len() < polls {
            let before = rig.remote.state_requests();
            rig.wait(1);
            elapsed += 1;
            assert!(elapsed < 1_000, "no poll");
            if rig.remote.state_requests() > before {
                intervals.push(std::mem::take(&mut elapsed));
            }
        }
        intervals
    }

    #[test]
    fn is_quick_after_a_command_then_steady() {
        let rig = Rig::remote();
        rig.play("a", 0);
        assert_eq!(intervals(&rig, 3), [1, 3, 3]);
        rig.player.pause();
        assert_eq!(intervals(&rig, 3), [1, 10, 10]);
    }

    #[test]
    fn slows_down_in_the_background_and_catches_up_in_the_foreground() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.player.set_foreground(false);
        assert_eq!(intervals(&rig, 3), [1, 30, 30]);
        rig.player.set_foreground(true);
        assert_eq!(intervals(&rig, 2), [1, 3]);
    }

    #[test]
    fn sees_the_next_track_start_even_in_the_background() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.player.set_foreground(false);
        rig.player.seek(secs(170));
        rig.wait(12);
        assert_eq!(rig.current(), "b");
    }

    #[test]
    fn obeys_the_rate_limit() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.wait(1);
        rig.remote.fail_next(PortError::RateLimited { retry_after: secs(42) });
        assert_eq!(intervals(&rig, 1), [3]);
        rig.player.pause();
        assert_eq!(intervals(&rig, 1), [42], "not even for a command");
        rig.remote.fail_next(PortError::RateLimited { retry_after: secs(17) });
        rig.player.resume();
        assert_eq!(intervals(&rig, 1), [17], "commands are limited too");
    }

    #[test]
    fn retries_calmly_when_the_network_is_down() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.notices();
        rig.remote.set_outage(Some(PortError::Offline));
        assert_eq!(intervals(&rig, 3), [1, 10, 10]);
        assert_eq!((rig.status(), rig.notices()), (PlaybackStatus::Playing, vec![]));
    }

    #[test]
    fn does_not_happen_when_playing_in_app() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.wait(60);
        assert_eq!(rig.remote.state_requests(), 0);
    }

    #[test]
    fn follows_what_other_apps_do() {
        let rig = Rig::remote();
        rig.play("a b c", 0);
        rig.wait(3);
        rig.remote.next().unwrap();
        rig.remote.seek(secs(30)).unwrap();
        rig.remote.set_volume(7).unwrap();
        rig.remote.set_repeat(RepeatMode::One).unwrap();
        rig.wait(1);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "c"));
        assert_eq!(rig.position(), secs(31));
        assert_eq!((rig.snapshot().volume, rig.snapshot().repeat), (Some(7), RepeatMode::One));
        rig.remote.pause().unwrap();
        rig.wait(3);
        assert_eq!(rig.status(), PlaybackStatus::Paused);
    }

    #[test]
    fn shows_music_started_elsewhere() {
        let rig = Rig::remote();
        rig.play("a b c", 0);
        rig.wait(3);
        let request = PlayRequest {
            context: PlayContext::Playlist("other".into()),
            tracks: vec!["x".into(), "y".into(), "z".into()],
            start: Some("y".into()),
            position: secs(20),
        };
        rig.remote.play(&request).unwrap();
        rig.wait(1);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("y", "z"));
        assert_eq!(rig.snapshot().context, Some(request.context));
        assert_eq!(rig.position(), secs(21));
    }

    #[test]
    fn shows_the_order_chosen_by_the_device() {
        let rig = Rig::remote();
        rig.play("a b c d", 0);
        rig.player.set_shuffled(true);
        rig.wait(1);
        assert_eq!(rig.upcoming(), "d c b");
        rig.player.next();
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("d", "c b"));
    }

    #[test]
    fn sees_a_track_that_plays_twice_in_a_row() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.player.enqueue(sample::tracks("a"));
        rig.player.seek(secs(175));
        rig.wait(12);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b"));
    }

    #[test]
    fn an_unchanged_answer_is_not_an_event() {
        let rig = Rig::remote();
        rig.play("a b c", 0);
        rig.player.set_shuffled(true);
        rig.wait(2);
        rig.snapshots();
        rig.wait(30);
        assert_eq!(rig.snapshots(), []);
    }

    #[test]
    fn a_late_answer_does_not_undo_a_newer_command() {
        let (rig, jobs) = slow_network();
        rig.play("a b", 0);
        jobs.run_all();
        rig.wait(1);
        jobs.run_all();
        rig.wait(3);
        // The question is on its way when the user pauses.
        rig.player.pause();
        jobs.run_one();
        assert_eq!(rig.status(), PlaybackStatus::Paused);
        jobs.run_all();
        rig.wait(1);
        jobs.run_all();
        assert_eq!((rig.status(), rig.remote.track().1), (PlaybackStatus::Paused, false));
    }

    #[test]
    fn a_service_slow_to_notice_a_command_does_not_undo_it() {
        type Act = fn(&Rig);
        let commands: [(&str, Act); 5] = [
            ("pause", |rig| rig.player.pause()),
            ("next", |rig| rig.player.next()),
            ("seek", |rig| rig.player.seek(secs(100))),
            ("volume", |rig| rig.player.set_volume(1)),
            ("repeat", |rig| rig.player.set_repeat(RepeatMode::One)),
        ];
        for (name, command) in commands {
            let rig = Rig::remote();
            rig.play("a b", 0);
            rig.wait(1);
            rig.remote.answer_late(2);
            command(&rig);
            let believed = rig.snapshot();
            for _ in 0..5 {
                rig.wait(1);
                let shown = rig.snapshot();
                assert_eq!(shown.status, believed.status, "{name}");
                assert_eq!(current(&shown), current(&believed), "{name}");
                assert_eq!((shown.volume, shown.repeat), (believed.volume, believed.repeat));
                let expected = believed.position_at(rig.clock.monotonic());
                assert_eq!(rig.position(), expected, "{name}");
            }
        }
    }

    #[test]
    fn a_first_start_is_not_undone_by_what_the_device_did_before() {
        let rig = Rig::remote();
        rig.remote.play(&request("old")).unwrap();
        rig.remote.pause().unwrap();
        rig.remote.answer_late(2);
        rig.play("a b", 0);
        for _ in 0..5 {
            rig.wait(1);
            assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Playing));
        }
    }

    #[test]
    fn a_command_that_really_had_no_effect_is_seen_in_the_end() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.wait(1);
        rig.player.pause();
        rig.remote.resume().unwrap();
        rig.wait(3);
        assert_eq!(rig.status(), PlaybackStatus::Playing);
    }

    #[test]
    fn news_from_another_app_are_not_mistaken_for_a_late_answer() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.wait(1);
        rig.player.pause();
        rig.remote.next().unwrap();
        rig.wait(1);
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
    }

    #[test]
    fn a_session_waiting_here_is_not_replaced_by_what_the_device_did_before() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.player.pause();
        rig.remote.remove_device(&"sp".into());
        rig.wait(5);
        rig.remote.add_device(sample::device("sp"));
        rig.remote.play(&request("old")).unwrap();
        rig.remote.pause().unwrap();
        rig.wait(11);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b"));
        rig.player.toggle();
        assert_eq!(rig.remote.track(), ("a".into(), true));
    }

    #[test]
    fn waits_for_commands_that_were_not_sent_yet() {
        let (rig, jobs) = slow_network();
        rig.play("a b", 0);
        rig.wait(10);
        assert_eq!(rig.remote.state_requests(), 0);
        assert_eq!(rig.status(), PlaybackStatus::Buffering);
        jobs.run_all();
        rig.wait(1);
        jobs.run_all();
        assert_eq!(rig.remote.state_requests(), 1);
    }

    #[test]
    fn a_device_that_disappears_pauses_playback_which_can_continue_on_another() {
        let rig = Rig::remote();
        rig.play("a b", 0);
        rig.wait(9);
        rig.remote.remove_device(&"sp".into());
        rig.wait(3);
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Paused, "a"));
        assert_eq!(rig.snapshot().output, Output::Remote(None));
        rig.remote.add_device(sample::device("tv"));
        rig.player.toggle();
        assert_eq!(rig.remote.track(), ("a".into(), true));
        assert!(device_state(&rig).position >= secs(9));
    }
}

mod waking_a_device {
    use super::*;

    fn without_device(app: FakePlayerApp) -> Rig {
        Setup { app, ..Setup::default() }.build()
    }

    #[test]
    fn launches_the_official_app_and_plays_on_it() {
        let rig = without_device(FakePlayerApp::installed());
        rig.player.play(album(), sample::tracks("a b"), Some(1), Some(true));
        assert_eq!((rig.app.launches(), rig.status()), (1, PlaybackStatus::Buffering));
        rig.wait(2);
        rig.remote.add_device(phone());
        rig.wait(1);
        assert_eq!(rig.remote.track(), ("b".into(), true));
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Playing, "b"));
        assert!(device_state(&rig).shuffle, "what was asked after the start is not lost");
        assert_eq!((rig.app.launches(), rig.notices()), (1, vec![]));
    }

    #[test]
    fn prefers_the_phone_to_a_speaker_in_another_room() {
        let rig = without_device(FakePlayerApp::installed());
        rig.remote.add_device(Device { active: false, ..sample::device("sp") });
        rig.remote.add_device(phone());
        rig.play("a", 0);
        rig.wait(1);
        assert_eq!(device_state(&rig).device.id, "ph".into());
    }

    #[test]
    fn goes_back_to_the_last_device() {
        let rig = Rig::remote();
        rig.remote.add_device(phone());
        rig.play("a", 0);
        rig.wait(1);
        // The device falls asleep, as they do after a few minutes of silence.
        rig.player.pause();
        rig.remote.add_device(Device { active: false, ..sample::device("sp") });
        rig.wait(11);
        rig.player.toggle();
        rig.wait(1);
        assert_eq!(device_state(&rig).device.id, "sp".into());
    }

    #[test]
    fn leaves_the_app_the_time_to_start() {
        let rig = without_device(FakePlayerApp::installed());
        rig.play("a", 0);
        rig.wait(9);
        rig.remote.add_device(phone());
        rig.wait(1);
        assert_eq!(rig.remote.track(), ("a".into(), true));
    }

    #[test]
    fn gives_up_after_a_while() {
        let rig = without_device(FakePlayerApp::installed());
        rig.play("a", 0);
        rig.wait(60);
        assert_eq!(rig.notices(), [Notice::NoRemoteDevice]);
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Paused, "a"));
        // The user opens the app and tries again.
        rig.remote.add_device(sample::device("ph"));
        rig.player.toggle();
        assert_eq!(rig.remote.track(), ("a".into(), true));
    }

    #[test]
    fn does_not_wait_for_an_app_that_is_not_installed() {
        let rig = without_device(FakePlayerApp::missing());
        rig.play("a", 0);
        rig.wait(1);
        assert_eq!(rig.notices(), [Notice::NoRemoteDevice]);
    }

    #[test]
    fn pausing_cancels() {
        let rig = without_device(FakePlayerApp::installed());
        rig.play("a", 0);
        rig.player.pause();
        rig.remote.add_device(phone());
        rig.wait(20);
        assert_eq!((rig.status(), rig.notices()), (PlaybackStatus::Paused, vec![]));
        assert_eq!(rig.remote.track(), ("-".into(), false));
    }

    #[test]
    fn plays_the_last_choice() {
        let rig = without_device(FakePlayerApp::installed());
        rig.play("a b", 0);
        rig.play("x y", 0);
        rig.player.next();
        rig.remote.add_device(phone());
        rig.wait(1);
        assert_eq!((rig.remote.track().0.as_str(), rig.current().as_str()), ("y", "y"));
        assert_eq!(rig.app.launches(), 1);
    }

    #[test]
    fn a_device_that_is_not_ready_at_once_is_tried_again() {
        let jobs = Arc::new(QueuedJobs::default());
        let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
        rig.play("a", 0);
        jobs.run_all();
        rig.remote.add_device(phone());
        rig.wait(1);
        jobs.run_one(); // Lists the devices.
        jobs.run_one(); // Transfers to the phone.
        rig.remote.fail_next(PortError::NoActiveDevice);
        jobs.run_all();
        assert_eq!((rig.status(), rig.remote.track().0), (PlaybackStatus::Buffering, "-".into()));
        rig.wait(1);
        jobs.run_all();
        assert_eq!((rig.remote.track(), rig.notices()), (("a".into(), true), vec![]));
        assert_eq!(rig.app.launches(), 1);
    }

    #[test]
    fn a_command_that_needs_no_sound_does_not_wake_anything() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.remote.remove_device(&"sp".into());
        rig.notices();
        rig.player.set_repeat(RepeatMode::All);
        assert_eq!(rig.notices(), [Notice::NoRemoteDevice]);
        assert_eq!(rig.app.launches(), 0);
    }
}

mod devices {
    use parking_lot::Mutex;

    use super::*;

    #[test]
    fn are_listed_for_the_user_to_choose() {
        let rig = Rig::remote();
        let listed = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&listed);
        rig.player.devices(move |devices| *sink.lock() = Some(devices));
        assert_eq!(listed.lock().take(), Some(Ok(vec![sample::device("sp")])));
    }

    #[test]
    fn transferring_moves_the_music() {
        let rig = Rig::remote();
        rig.remote.add_device(phone());
        rig.play("a b", 0);
        rig.player.devices(|_| {});
        rig.player.transfer("ph".into());
        assert_eq!(device_state(&rig).device.id, "ph".into());
        assert_eq!(rig.remote.track(), ("a".into(), true));
        let Output::Remote(Some(device)) = rig.snapshot().output.clone() else {
            panic!("no device shown");
        };
        assert_eq!((device.id, device.active), ("ph".into(), true));
    }

    #[test]
    fn transferring_does_not_start_paused_music() {
        let rig = Rig::remote();
        rig.remote.add_device(phone());
        rig.play("a b", 0);
        rig.player.pause();
        rig.player.transfer("ph".into());
        assert_eq!(
            (rig.remote.track(), rig.status()),
            (("a".into(), false), PlaybackStatus::Paused)
        );
    }

    #[test]
    fn a_choice_made_while_waking_ends_the_search() {
        let rig = Setup::default().build();
        rig.play("a", 0);
        rig.remote.add_device(Device { active: false, ..sample::device("sp") });
        rig.remote.add_device(phone());
        rig.player.transfer("sp".into());
        assert_eq!(rig.remote.track(), ("a".into(), true));
        assert_eq!(device_state(&rig).device.id, "sp".into());
    }

    #[test]
    fn a_device_that_is_gone_is_reported() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.notices();
        rig.player.transfer("ghost".into());
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::NotFound)]);
        assert_eq!((rig.status(), rig.remote.track().1), (PlaybackStatus::Playing, true));
    }
}
