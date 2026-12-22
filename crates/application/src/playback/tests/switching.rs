use super::*;
use crate::{Output, playback::PlaybackMode, testing::QueuedJobs};
use sillon_domain::RepeatMode;

/// Plays in-app next to a speaker that is ready.
fn with_speaker() -> Rig {
    let rig = Rig::in_app();
    rig.remote.add_device(sample::device("sp"));
    rig
}

mod refusal {
    use super::*;

    #[test]
    fn continues_on_a_device_where_it_was() {
        let rig = with_speaker();
        rig.play("a b c", 1);
        rig.engine.play_for(secs(42));
        rig.notices();
        rig.engine.fail(PortError::NativePlaybackRefused);

        assert_eq!(rig.notices(), [Notice::SwitchedToRemote]);
        assert_eq!(rig.remote.track(), ("b".into(), true));
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "c"));
        assert_eq!((rig.position(), rig.status()), (secs(42), PlaybackStatus::Playing));
        assert_eq!(rig.snapshot().context, Some(album()));
        assert!(matches!(rig.snapshot().output, Output::Remote(_)));
        assert!(rig.engine.load().is_none());
        assert!(rig.player.is_in_app_refused());
    }

    #[test]
    fn is_final_and_announced_once() {
        let rig = with_speaker();
        rig.play("a", 0);
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.notices();
        rig.player.set_in_app_enabled(false);
        rig.player.set_in_app_enabled(true);
        rig.player.play(album(), sample::tracks("x"), None, None);
        assert_eq!((rig.remote.track().0.as_str(), rig.notices()), ("x", vec![]));
        assert!(rig.engine.load().is_none());
    }

    #[test]
    fn says_nothing_about_the_next_account() {
        let rig = with_speaker();
        rig.play("a", 0);
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.player.reset();
        assert!(!rig.player.is_in_app_refused());
        rig.play("x", 0);
        assert_eq!(rig.engine.track(), "x");
    }

    #[test]
    fn does_not_start_music_that_was_paused_meanwhile() {
        let rig = with_speaker();
        rig.player.play(album(), sample::tracks("a"), None, None);
        rig.player.pause();
        rig.engine.fail(PortError::NativePlaybackRefused);
        assert_eq!((rig.status(), rig.remote.track().1), (PlaybackStatus::Paused, false));
        rig.player.toggle();
        assert_eq!(rig.remote.track(), ("a".into(), true));
    }

    #[test]
    fn is_only_reported_when_in_app_playback_was_required() {
        let rig = with_speaker();
        rig.player.set_mode(PlaybackMode::InApp);
        rig.play("a", 0);
        rig.notices();
        rig.engine.fail(PortError::NativePlaybackRefused);
        let refused = Notice::ActionFailed(PortError::NativePlaybackRefused);
        assert_eq!(rig.notices(), [refused]);
        assert_eq!((rig.status(), rig.remote.track().0.as_str()), (PlaybackStatus::Paused, "-"));
        assert_eq!(rig.snapshot().output, Output::InApp);
    }

    #[test]
    fn keeps_what_was_added_by_hand_and_the_modes() {
        let rig = with_speaker();
        rig.play("a b", 0);
        rig.player.enqueue(sample::tracks("x"));
        rig.player.set_repeat(RepeatMode::All);
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.wait(1);
        assert_eq!((rig.upcoming().as_str(), rig.snapshot().repeat), ("x b", RepeatMode::All));
        rig.player.next();
        assert_eq!(rig.remote.track().0, "x");
    }

    #[test]
    fn a_track_added_by_hand_continues_with_what_followed_it() {
        let rig = with_speaker();
        rig.play("a b", 0);
        rig.player.enqueue(sample::tracks("x y"));
        rig.player.next();
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.wait(1);
        assert_eq!((rig.remote.track().0.as_str(), rig.upcoming().as_str()), ("x", "y b"));
        rig.player.next();
        rig.player.next();
        assert_eq!((rig.remote.track().0.as_str(), rig.current().as_str()), ("b", "b"));
    }

    #[test]
    fn without_any_device_the_music_waits_for_one() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.notices();
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.wait(20);
        assert_eq!(rig.notices(), [Notice::SwitchedToRemote, Notice::NoRemoteDevice]);
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Paused, "a"));
    }
}

mod choice {
    use super::*;

    #[test]
    fn automatic_plays_in_app_only_when_it_is_enabled() {
        let rig = Rig::remote();
        rig.play("a", 0);
        assert!(matches!(rig.snapshot().output, Output::Remote(_)));
        rig.player.set_in_app_enabled(true);
        assert_eq!(
            (rig.snapshot().output.clone(), rig.engine.track()),
            (Output::InApp, "a".into())
        );
        assert!(!rig.remote.track().1, "one sound at a time");
    }

    #[test]
    fn changing_the_mode_moves_the_music() {
        let rig = with_speaker();
        rig.play("a b", 0);
        rig.clock.advance(secs(10));
        rig.player.set_mode(PlaybackMode::Remote);
        assert_eq!((rig.remote.track(), rig.position()), (("a".into(), true), secs(10)));
        assert!(rig.engine.load().is_none());
        rig.clock.advance(secs(10));
        rig.player.set_mode(PlaybackMode::InApp);
        assert!(!rig.remote.track().1);
        let load = rig.engine.load().unwrap();
        assert_eq!((load.track, load.position, load.playing), ("a".into(), secs(20), true));
        assert_eq!(rig.upcoming(), "b");
        assert_eq!(rig.player.mode(), PlaybackMode::InApp);
    }

    #[test]
    fn changing_the_mode_does_not_start_paused_music() {
        let rig = with_speaker();
        rig.play("a", 0);
        rig.player.pause();
        rig.player.set_mode(PlaybackMode::Remote);
        assert_eq!((rig.status(), rig.remote.track().0.as_str()), (PlaybackStatus::Paused, "-"));
    }

    #[test]
    fn a_device_can_be_chosen_and_left() {
        let rig = with_speaker();
        rig.play("a b", 0);
        rig.player.transfer("sp".into());
        assert_eq!((rig.remote.track(), rig.engine.track()), (("a".into(), true), "-".into()));
        rig.player.next();
        assert_eq!(rig.remote.track().0, "b");
        rig.player.transfer_here();
        assert_eq!((rig.engine.track().as_str(), rig.remote.track().1), ("b", false));
    }

    #[test]
    fn a_chosen_device_is_kept_until_the_mode_is_chosen_again() {
        let rig = with_speaker();
        rig.play("a", 0);
        rig.player.transfer("sp".into());
        // The session in-app playback needs comes and goes with the network.
        rig.player.set_in_app_enabled(false);
        rig.player.set_in_app_enabled(true);
        assert!(matches!(rig.snapshot().output, Output::Remote(_)));
        rig.player.set_mode(PlaybackMode::Automatic);
        assert_eq!(rig.snapshot().output, Output::InApp);
    }

    #[test]
    fn staying_here_is_refused_when_nothing_can_play_here() {
        let rig = Rig::remote();
        rig.player.transfer_here();
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::Unsupported)]);
        let rig = with_speaker();
        rig.play("a", 0);
        rig.engine.fail(PortError::NativePlaybackRefused);
        rig.notices();
        rig.player.transfer_here();
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::NativePlaybackRefused)]);
    }

    #[test]
    fn answers_from_before_a_switch_are_ignored() {
        let jobs = Arc::new(QueuedJobs::default());
        let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
        rig.remote.add_device(sample::device("sp"));
        rig.play("a", 0);
        jobs.run_all();
        rig.wait(1);
        // The device is being asked for its state when the music leaves it.
        rig.player.set_in_app_enabled(true);
        rig.engine.start();
        rig.player.play(album(), sample::tracks("b"), None, None);
        rig.engine.start();
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
        assert_eq!(rig.snapshot().output, Output::InApp);
        assert!(!rig.remote.track().1);
    }

    #[test]
    fn a_failure_from_before_a_switch_does_not_disturb_the_new_session() {
        let jobs = Arc::new(QueuedJobs::default());
        let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
        rig.remote.add_device(sample::device("sp"));
        rig.play("a b", 0);
        jobs.run_all();
        rig.player.seek(secs(20));
        rig.player.set_in_app_enabled(true);
        rig.player.set_in_app_enabled(false);
        rig.notices();
        rig.remote.fail_next(PortError::Forbidden);
        jobs.run_all();
        assert_eq!((rig.notices(), rig.remote.track()), (vec![], ("a".into(), true)));
        assert_eq!((rig.position(), rig.upcoming().as_str()), (secs(20), "b"));
    }
}

mod farewell {
    use super::*;

    #[test]
    fn a_device_picked_by_someone_is_not_a_choice_of_the_next_one() {
        let rig = with_speaker();
        rig.play("a", 0);
        rig.player.transfer("sp".into());
        rig.player.reset();
        assert!(!rig.remote.track().1);
        rig.play("x", 0);
        assert_eq!(rig.engine.track(), "x");
    }

    #[test]
    fn nothing_is_stopped_nor_reported_when_no_device_was_found() {
        let rig = Setup::default().build();
        rig.player.play(album(), sample::tracks("a"), None, None);
        rig.player.set_in_app_enabled(true);
        rig.engine.start();
        rig.wait(3);
        assert_eq!((rig.status(), rig.notices()), (PlaybackStatus::Playing, vec![]));
    }

    #[test]
    fn a_device_that_does_not_stop_is_nobody_s_business() {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.notices();
        rig.remote.fail_next(PortError::Unauthorized);
        rig.player.reset();
        assert_eq!(rig.notices(), []);
    }

    #[test]
    fn a_late_farewell_does_not_disturb_what_follows() {
        let jobs = Arc::new(QueuedJobs::default());
        let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
        rig.remote.add_device(sample::device("sp"));
        rig.play("a b", 0);
        jobs.run_all();
        rig.player.set_volume(30);
        rig.player.set_in_app_enabled(true);
        rig.player.pause();
        rig.player.transfer("sp".into());
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
        assert!(!rig.remote.track().1);
        rig.remote.fail_next(PortError::Offline);
        rig.player.toggle();
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("a", "b"));
    }
}
