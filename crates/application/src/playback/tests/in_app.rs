use super::*;
use crate::{Capabilities, Output, ports::EngineEvent};
use sillon_domain::{RepeatMode, Track};

fn unplayable(id: &str) -> Track {
    Track { playable: false, ..sample::track(id) }
}

mod starting {
    use super::*;

    #[test]
    fn a_new_player_is_idle() {
        let rig = Rig::in_app();
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Idle, "-"));
        assert_eq!(rig.snapshot().output, Output::InApp);
    }

    #[test]
    fn plays_the_chosen_track_as_soon_as_the_engine_has_it() {
        let rig = Rig::in_app();
        rig.player.play(album(), sample::tracks("a b c"), Some(1), None);
        assert_eq!((rig.status(), rig.engine.track().as_str()), (PlaybackStatus::Buffering, "b"));
        rig.engine.start();
        assert_eq!((rig.status(), rig.current().as_str()), (PlaybackStatus::Playing, "b"));
        assert_eq!(rig.upcoming(), "c");
        assert_eq!(rig.snapshot().context, Some(album()));
    }

    #[test]
    fn can_choose_the_shuffle_mode() {
        let rig = Rig::in_app();
        rig.player.play(album(), sample::tracks("a b c d e f g h"), Some(2), Some(true));
        assert!(rig.snapshot().shuffled);
        assert_eq!(rig.current(), "c");
        assert_ne!(rig.upcoming(), "d e f g h");
        rig.player.play(album(), sample::tracks("a b c"), Some(0), None);
        assert!(rig.snapshot().shuffled, "`None` keeps the mode");
        rig.player.play(album(), sample::tracks("a b c"), Some(0), Some(false));
        assert_eq!(rig.upcoming(), "b c");
    }

    #[test]
    fn a_context_without_playable_tracks_leaves_the_music_alone() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.notices();
        rig.player.play(PlayContext::Tracks, vec![unplayable("x")], None, None);
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::NotFound)]);
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Playing));
    }

    #[test]
    fn offers_everything_the_engine_can_do() {
        let rig = Rig::in_app();
        let snapshot = rig.snapshot();
        assert_eq!(snapshot.capabilities, Capabilities { edit_queue: true, audio_effects: true });
        assert_eq!(snapshot.volume, Some(100));
    }
}

mod transport {
    use super::*;

    #[test]
    fn toggle_pauses_and_resumes_where_it_was() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.clock.advance(secs(10));
        rig.player.toggle();
        assert_eq!((rig.status(), rig.engine.is_playing()), (PlaybackStatus::Paused, false));
        rig.clock.advance(secs(60));
        assert_eq!(rig.position(), secs(10));
        rig.player.toggle();
        assert_eq!((rig.status(), rig.engine.is_playing()), (PlaybackStatus::Playing, true));
        rig.clock.advance(secs(5));
        assert_eq!(rig.position(), secs(15));
    }

    #[test]
    fn toggle_while_loading_cancels_the_start() {
        let rig = Rig::in_app();
        rig.player.play(album(), sample::tracks("a"), None, None);
        rig.player.toggle();
        rig.engine.start();
        assert_eq!((rig.status(), rig.engine.is_playing()), (PlaybackStatus::Paused, false));
    }

    #[test]
    fn next_skips_even_when_a_track_repeats() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.player.set_repeat(RepeatMode::One);
        rig.player.next();
        assert_eq!((rig.current().as_str(), rig.engine.track().as_str()), ("b", "b"));
    }

    #[test]
    fn next_on_the_last_track_stops_at_its_beginning() {
        let rig = Rig::in_app();
        rig.play("a b", 1);
        rig.engine.play_for(secs(30));
        rig.player.next();
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Paused));
        assert_eq!((rig.position(), rig.engine.track().as_str()), (Duration::ZERO, "-"));
        rig.player.resume();
        assert_eq!(rig.engine.track(), "b");
    }

    #[test]
    fn previous_restarts_the_track_after_three_seconds() {
        let rig = Rig::in_app();
        rig.play("a b", 1);
        rig.engine.play_for(Duration::from_millis(3_001));
        rig.player.previous();
        assert_eq!((rig.current().as_str(), rig.position()), ("b", Duration::ZERO));
        assert_eq!(rig.engine.load().unwrap().position, Duration::ZERO);
        rig.wait(3);
        rig.player.previous();
        assert_eq!((rig.current().as_str(), rig.engine.track().as_str()), ("a", "a"));
    }

    #[test]
    fn seek_stays_within_the_track() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.player.seek(secs(42));
        assert_eq!((rig.position(), rig.engine.load().unwrap().position), (secs(42), secs(42)));
        rig.player.seek(secs(9_999));
        assert_eq!(rig.position(), sample::TRACK_DURATION);
        assert_eq!(rig.engine.load().unwrap().position, sample::TRACK_DURATION);
    }

    #[test]
    fn a_position_measured_before_a_seek_does_not_move_the_playhead_back() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        let stale = EngineEvent::Position { entry: rig.entry("a"), position: secs(1) };
        rig.player.seek(secs(100));
        rig.engine.emit(stale.clone());
        assert_eq!(rig.position(), secs(100));
        rig.clock.advance(secs(2));
        rig.engine.emit(stale);
        assert_eq!(rig.position(), secs(1), "the engine has the last word");
    }

    #[test]
    fn volume_is_a_percentage() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.player.set_volume(30);
        assert_eq!((rig.snapshot().volume, rig.engine.volume()), (Some(30), Some(0.3)));
        rig.player.set_volume(200);
        assert_eq!((rig.snapshot().volume, rig.engine.volume()), (Some(100), Some(1.0)));
    }

    #[test]
    fn repeat_cycles_and_shuffle_keeps_the_current_track() {
        let rig = Rig::in_app();
        rig.play("a b c d e f g h", 0);
        rig.player.cycle_repeat();
        assert_eq!(rig.snapshot().repeat, RepeatMode::All);
        rig.player.set_shuffled(true);
        assert_eq!(rig.current(), "a");
        assert_ne!(rig.upcoming(), "b c d e f g h");
        rig.player.set_shuffled(false);
        assert_eq!(rig.upcoming(), "b c d e f g h");
    }
}

mod queue {
    use super::*;

    #[test]
    fn tracks_added_by_hand_play_first_and_in_order() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.notices();
        rig.player.enqueue(sample::tracks("x"));
        rig.player.enqueue_next(sample::tracks("v w"));
        assert_eq!((rig.upcoming().as_str(), rig.snapshot().manual_len), ("v w x b", 3));
        assert_eq!(
            rig.notices(),
            [Notice::AddedToQueue { count: 1 }, Notice::AddedToQueue { count: 2 }]
        );
    }

    #[test]
    fn a_track_that_cannot_be_played_is_not_added() {
        let rig = Rig::in_app();
        rig.player.enqueue(vec![unplayable("x")]);
        assert_eq!((rig.notices(), rig.upcoming()), (vec![unavailable("x")], String::new()));
    }

    #[test]
    fn a_queue_built_by_hand_can_be_started() {
        let rig = Rig::in_app();
        rig.player.enqueue(sample::tracks("x y"));
        assert_eq!(rig.status(), PlaybackStatus::Idle);
        rig.player.resume();
        assert_eq!((rig.engine.track().as_str(), rig.upcoming().as_str()), ("x", "y"));
    }

    #[test]
    fn can_be_edited() {
        let rig = Rig::in_app();
        rig.play("a b c d", 0);
        rig.player.enqueue(sample::tracks("x"));
        rig.player.remove(rig.entry("b"));
        rig.player.move_entry(rig.entry("d"), 1);
        assert_eq!(rig.upcoming(), "x d c");
        rig.player.clear_manual();
        assert_eq!(rig.upcoming(), "d c");
        rig.player.jump_to(rig.entry("c"));
        assert_eq!((rig.current().as_str(), rig.engine.track().as_str()), ("c", "c"));
    }
}

mod following {
    use super::*;

    #[test]
    fn the_next_track_is_prepared_when_the_engine_asks() {
        let rig = Rig::in_app();
        rig.play("a b c", 0);
        assert_eq!(rig.engine.next(), None);
        rig.engine.need_next();
        assert_eq!(rig.engine.next(), Some("b".into()));
        rig.engine.finish();
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Playing));
        assert_eq!((rig.position(), rig.upcoming().as_str()), (Duration::ZERO, "c"));
    }

    #[test]
    fn a_change_of_queue_changes_what_was_prepared() {
        let rig = Rig::in_app();
        rig.play("a b c", 0);
        rig.engine.need_next();
        rig.player.enqueue_next(sample::tracks("x"));
        assert_eq!(rig.engine.next(), Some("x".into()));
        rig.player.set_repeat(RepeatMode::One);
        assert_eq!(rig.engine.next(), Some("a".into()));
    }

    #[test]
    fn a_track_that_started_just_before_the_queue_changed_is_followed() {
        let rig = Rig::in_app();
        rig.play("a b c", 0);
        rig.engine.need_next();
        let started = EngineEvent::Started { entry: rig.entry("b"), position: Duration::ZERO };
        rig.player.enqueue_next(sample::tracks("x"));
        rig.engine.emit(started);
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "x c"));
    }

    #[test]
    fn a_removed_track_that_already_started_gives_way_to_the_next() {
        let rig = Rig::in_app();
        rig.play("a b c", 0);
        rig.engine.need_next();
        let started = EngineEvent::Started { entry: rig.entry("b"), position: Duration::ZERO };
        rig.player.remove(rig.entry("b"));
        rig.engine.emit(started);
        assert_eq!((rig.current().as_str(), rig.engine.track().as_str()), ("c", "c"));
    }

    #[test]
    fn a_repeated_track_starts_again() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.player.set_repeat(RepeatMode::One);
        for _ in 0..3 {
            rig.engine.need_next();
            rig.engine.play_for(secs(100));
            rig.engine.finish();
            assert_eq!((rig.current().as_str(), rig.position()), ("a", Duration::ZERO));
        }
    }

    #[test]
    fn a_track_that_ends_unprepared_is_followed_anyway() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.engine.finish();
        assert_eq!((rig.engine.track().as_str(), rig.status()), ("b", PlaybackStatus::Buffering));
    }

    #[test]
    fn the_end_of_the_queue_pauses_on_the_last_track() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.engine.need_next();
        rig.engine.play_for(sample::TRACK_DURATION);
        rig.engine.finish();
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
        assert_eq!(rig.position(), Duration::ZERO);
        rig.player.toggle();
        assert_eq!(rig.engine.track(), "a");
    }
}

mod engine_events {
    use super::*;

    #[test]
    fn events_about_a_track_that_was_replaced_are_ignored() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        let a = rig.entry("a");
        rig.player.next();
        rig.engine.start();
        for event in [
            EngineEvent::Started { entry: a, position: secs(9) },
            EngineEvent::Position { entry: a, position: secs(9) },
            EngineEvent::Buffering { entry: a },
            EngineEvent::NextNeeded { entry: a },
            EngineEvent::Finished { entry: a },
            EngineEvent::Failed { entry: a, error: PortError::NotFound },
        ] {
            let before = rig.snapshot();
            rig.engine.emit(event.clone());
            assert_eq!(rig.snapshot(), before, "{event:?}");
        }
    }

    #[test]
    fn buffering_stops_the_clock_until_the_sound_is_back() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.clock.advance(secs(10));
        rig.engine.emit(EngineEvent::Buffering { entry: rig.entry("a") });
        rig.clock.advance(secs(5));
        assert_eq!((rig.status(), rig.position()), (PlaybackStatus::Buffering, secs(10)));
        rig.engine.emit(EngineEvent::Position { entry: rig.entry("a"), position: secs(10) });
        assert_eq!(rig.status(), PlaybackStatus::Playing);
    }

    #[test]
    fn a_position_that_was_expected_is_not_worth_an_event() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.snapshots();
        let half = Duration::from_millis(500);
        for _ in 0..20 {
            rig.clock.advance(half);
            rig.engine.play_for(half);
        }
        assert_eq!(rig.snapshots(), []);
        rig.engine.play_for(secs(2));
        assert_eq!(rig.snapshots().len(), 1, "a jump is");
        assert_eq!(rig.position(), secs(12));
    }

    #[test]
    fn echoes_of_pauses_do_not_undo_a_resume() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.player.pause();
        rig.player.resume();
        rig.player.pause();
        // The engine says again where it is paused.
        rig.player.seek(secs(60));
        rig.player.resume();
        for position in [1, 2, 60] {
            rig.engine.emit(EngineEvent::Paused { position: secs(position) });
            assert_eq!((rig.status(), rig.position()), (PlaybackStatus::Playing, secs(60)));
        }
    }

    #[test]
    fn the_echo_of_a_pause_does_not_move_the_next_track() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.player.pause();
        rig.player.next();
        rig.engine.emit(EngineEvent::Paused { position: secs(50) });
        assert_eq!((rig.current().as_str(), rig.position()), ("b", Duration::ZERO));
    }

    #[test]
    fn a_pause_shows_where_the_engine_really_stopped() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.wait(8);
        rig.player.pause();
        rig.engine.emit(EngineEvent::Paused { position: secs(7) });
        assert_eq!((rig.status(), rig.position()), (PlaybackStatus::Paused, secs(7)));
    }

    #[test]
    fn a_late_position_does_not_undo_a_pause() {
        let rig = Rig::in_app();
        rig.play("a", 0);
        rig.player.pause();
        rig.engine.play_for(Duration::from_millis(100));
        assert_eq!(rig.status(), PlaybackStatus::Paused);
    }
}

mod failures {
    use super::*;

    #[test]
    fn an_unavailable_track_is_skipped() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.notices();
        rig.engine.fail(PortError::NotFound);
        assert_eq!((rig.engine.track().as_str(), rig.notices()), ("b", vec![unavailable("a")]));
    }

    #[test]
    fn gives_up_after_three_failures_in_a_row() {
        let rig = Rig::in_app();
        rig.play("a b c d e", 0);
        rig.notices();
        for _ in 0..3 {
            rig.engine.fail(PortError::Protocol("bad header".into()));
        }
        assert_eq!((rig.current().as_str(), rig.status()), ("c", PlaybackStatus::Paused));
        assert_eq!(rig.notices(), ["a", "b", "c"].map(unavailable));
        rig.player.resume();
        rig.engine.fail(PortError::NotFound);
        assert_eq!(rig.engine.track(), "d", "asking again gives another chance");
    }

    #[test]
    fn a_track_on_repeat_is_not_tried_for_ever() {
        let rig = Rig::in_app();
        rig.player.set_repeat(RepeatMode::One);
        rig.play("a b", 0);
        rig.engine.fail(PortError::NotFound);
        assert_eq!(rig.engine.track(), "b");
    }

    #[test]
    fn a_track_that_plays_resets_the_count() {
        let rig = Rig::in_app();
        rig.play("a b c d e f", 0);
        for _ in 0..2 {
            rig.engine.fail(PortError::NotFound);
            rig.engine.fail(PortError::NotFound);
            rig.engine.start();
        }
        assert_eq!((rig.current().as_str(), rig.status()), ("e", PlaybackStatus::Playing));
    }

    #[test]
    fn being_offline_pauses_instead_of_skipping() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.engine.play_for(secs(50));
        rig.notices();
        rig.engine.fail(PortError::Offline);
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::Offline)]);
        rig.player.resume();
        assert_eq!(rig.engine.load().unwrap().position, secs(50));
    }

    #[test]
    fn a_missing_audio_output_is_not_the_fault_of_the_track() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.notices();
        rig.engine.fail(PortError::NoActiveDevice);
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
        assert_eq!(rig.notices(), [Notice::ActionFailed(PortError::NoActiveDevice)]);
    }

    #[test]
    fn a_failure_while_paused_skips_silently_to_a_paused_track() {
        let rig = Rig::in_app();
        rig.player.play(album(), sample::tracks("a b"), None, None);
        rig.player.pause();
        rig.engine.fail(PortError::NotFound);
        assert_eq!((rig.current().as_str(), rig.status()), ("b", PlaybackStatus::Paused));
        assert!(!rig.engine.is_playing());
    }

    #[test]
    fn a_next_track_that_cannot_be_prepared_is_replaced() {
        let rig = Rig::in_app();
        rig.play("a b c", 0);
        rig.engine.need_next();
        rig.notices();
        rig.engine
            .emit(EngineEvent::NextFailed { entry: rig.entry("b"), error: PortError::NotFound });
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Playing));
        assert_eq!((rig.upcoming().as_str(), rig.engine.next()), ("c", Some("c".into())));
        assert_eq!(rig.notices(), [unavailable("b")]);
    }

    #[test]
    fn preparing_does_not_empty_the_queue_when_everything_fails() {
        let rig = Rig::in_app();
        rig.play("a b c d e f", 0);
        rig.engine.need_next();
        for _ in 0..9 {
            let next = rig.engine.next().map(|track| rig.entry(track.as_str()));
            let Some(entry) = next else { break };
            rig.engine.emit(EngineEvent::NextFailed { entry, error: PortError::NotFound });
        }
        assert_eq!((rig.status(), rig.upcoming().as_str()), (PlaybackStatus::Playing, "d e f"));
        rig.engine.finish();
        assert_eq!(rig.engine.track(), "d", "tried once more when its turn comes");
        rig.engine.fail(PortError::NotFound);
        assert_eq!(rig.status(), PlaybackStatus::Paused, "third failure");
    }

    #[test]
    fn an_offline_preparation_waits_for_the_end_of_the_track() {
        let rig = Rig::in_app();
        rig.play("a b", 0);
        rig.engine.need_next();
        rig.notices();
        rig.engine
            .emit(EngineEvent::NextFailed { entry: rig.entry("b"), error: PortError::Offline });
        assert_eq!((rig.status(), rig.upcoming().as_str()), (PlaybackStatus::Playing, "b"));
        assert_eq!((rig.engine.next(), rig.notices()), (None, vec![]));
        rig.engine.finish();
        assert_eq!(rig.engine.track(), "b");
    }

    #[test]
    fn a_track_on_repeat_goes_on_when_its_next_turn_cannot_be_prepared() {
        for error in [PortError::Offline, PortError::NotFound] {
            let rig = Rig::in_app();
            rig.play("a b", 0);
            rig.player.set_repeat(RepeatMode::One);
            rig.engine.need_next();
            rig.notices();
            rig.engine.emit(EngineEvent::NextFailed { entry: rig.entry("a"), error });
            assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Playing));
            assert!(rig.engine.is_playing());
            assert_eq!(rig.notices(), []);
            rig.engine.finish();
            assert_eq!(rig.engine.track(), "a", "tried again when its turn comes");
        }
    }
}
