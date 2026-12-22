use super::*;
use crate::testing::QueuedJobs;
use sillon_domain::{MediaUri, RepeatMode, Track};

fn suggesting(ids: &str) -> Rig {
    let rig = Rig::in_app();
    rig.radio.answer_with(Ok(sample::tracks(ids)));
    rig
}

#[test]
fn similar_tracks_follow_the_last_one() {
    let rig = suggesting("r s");
    rig.play("a b", 0);
    assert_eq!(rig.upcoming(), "b");
    rig.engine.finish();
    rig.engine.start();
    assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "r s"));
    assert_eq!(rig.radio.seeds(), [MediaUri::Track("b".into())]);
    assert_eq!(rig.snapshot().context, Some(album()));
}

#[test]
fn tracks_heard_recently_are_left_out() {
    let rig = suggesting("");
    rig.play("z", 0);
    rig.radio.answer_with(Ok(sample::tracks("z b r a r s")));
    rig.play("a b", 1);
    assert_eq!(rig.upcoming(), "r s");
}

#[test]
fn tracks_that_cannot_be_played_are_left_out() {
    let rig = Rig::in_app();
    let hidden = Track { playable: false, ..sample::track("q") };
    rig.radio.answer_with(Ok(vec![hidden, sample::track("r")]));
    rig.play("a", 0);
    assert_eq!(rig.upcoming(), "r");
}

#[test]
fn nothing_is_fetched_while_the_context_goes_on() {
    let rig = suggesting("r");
    rig.play("a b", 0);
    rig.player.enqueue(sample::tracks("x"));
    rig.engine.need_next();
    assert_eq!(rig.radio.seeds(), []);
}

#[test]
fn tracks_added_by_hand_play_before_the_similar_ones() {
    let rig = suggesting("r");
    rig.play("a", 0);
    rig.player.enqueue(sample::tracks("x"));
    assert_eq!(rig.upcoming(), "x r");
}

#[test]
fn a_repeated_context_does_not_end() {
    let rig = suggesting("r");
    rig.player.set_repeat(RepeatMode::All);
    rig.play("a", 0);
    rig.engine.need_next();
    assert_eq!((rig.radio.seeds(), rig.engine.next()), (vec![], Some("a".into())));
}

#[test]
fn can_be_turned_off() {
    let rig = suggesting("r");
    rig.player.set_autoplay(false);
    rig.play("a", 0);
    rig.engine.finish();
    assert_eq!((rig.status(), rig.radio.seeds()), (PlaybackStatus::Paused, vec![]));
}

#[test]
fn stays_silent_and_does_not_insist_when_unsupported() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.engine.need_next();
    rig.play("b", 0);
    rig.engine.finish();
    assert_eq!((rig.notices(), rig.radio.seeds().len()), (vec![], 1));
    assert_eq!(rig.status(), PlaybackStatus::Paused);
}

#[test]
fn a_failure_gets_a_second_chance_near_the_end() {
    let rig = Rig::in_app();
    rig.radio.answer_with(Err(PortError::Offline));
    rig.play("a", 0);
    assert_eq!((rig.upcoming(), rig.notices()), (String::new(), vec![]));
    rig.radio.answer_with(Ok(sample::tracks("r")));
    rig.engine.play_for(secs(100));
    assert_eq!(rig.upcoming(), "", "not on every occasion");
    rig.engine.need_next();
    assert_eq!((rig.upcoming().as_str(), rig.engine.next()), ("r", Some("r".into())));
}

mod slow {
    use super::*;

    fn slow() -> (Rig, Arc<QueuedJobs>) {
        let jobs = Arc::new(QueuedJobs::default());
        let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
        rig.player.set_in_app_enabled(true);
        rig.radio.answer_with(Ok(sample::tracks("r s")));
        (rig, jobs)
    }

    #[test]
    fn tracks_that_arrive_after_the_end_play_at_once() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.engine.finish();
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Buffering));
        jobs.run_all();
        assert_eq!((rig.engine.track().as_str(), rig.upcoming().as_str()), ("r", "s"));
    }

    #[test]
    fn the_music_ends_when_nothing_arrives() {
        let (rig, jobs) = slow();
        rig.radio.answer_with(Err(PortError::Offline));
        rig.play("a", 0);
        rig.engine.finish();
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.status()), ("a", PlaybackStatus::Paused));
    }

    #[test]
    fn pausing_while_waiting_is_respected() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.engine.finish();
        rig.player.pause();
        jobs.run_all();
        assert_eq!((rig.status(), rig.engine.is_playing()), (PlaybackStatus::Paused, false));
        assert_eq!(rig.upcoming(), "r s");
    }

    #[test]
    fn a_choice_that_leads_nowhere_does_not_cancel_the_wait() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.engine.finish();
        rig.player.play(PlayContext::Tracks, vec![], None, None);
        jobs.run_all();
        assert_eq!(rig.engine.track(), "r");
    }

    #[test]
    fn a_new_context_does_not_wait_for_the_suggestions_of_the_old_one() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.play("b", 0);
        rig.engine.finish();
        assert_eq!(rig.status(), PlaybackStatus::Buffering);
        jobs.run_all();
        assert_eq!((rig.engine.track().as_str(), rig.radio.seeds().len()), ("r", 2));
    }

    #[test]
    fn suggestions_for_an_abandoned_context_are_dropped() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.player.play(album(), sample::tracks("b c"), None, None);
        jobs.run_all();
        assert_eq!(rig.upcoming(), "c");
    }

    #[test]
    fn suggestions_for_another_context_are_not_mistaken_for_ours() {
        let (rig, jobs) = slow();
        rig.play("a", 0);
        rig.play("b", 0);
        rig.engine.finish();
        rig.radio.answer_with(Ok(sample::tracks("old")));
        while rig.radio.seeds().is_empty() {
            jobs.run_one();
        }
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", ""));
        rig.radio.answer_with(Ok(sample::tracks("new")));
        jobs.run_all();
        assert_eq!(rig.engine.track(), "new");
    }

    #[test]
    fn suggestions_nobody_wants_anymore_are_dropped() {
        type Act = fn(&Player);
        let changes: [Act; 2] =
            [|player| player.set_autoplay(false), |player| player.set_repeat(RepeatMode::All)];
        for change in changes {
            let (rig, jobs) = slow();
            rig.play("a", 0);
            change(&rig.player);
            jobs.run_all();
            assert_eq!(rig.upcoming(), "");
        }
    }

    #[test]
    fn a_radio_that_arrives_too_late_does_not_interrupt() {
        let (rig, jobs) = slow();
        rig.player.start_radio(sample::track("seed"));
        rig.player.play(album(), sample::tracks("b c"), None, None);
        jobs.run_all();
        assert_eq!((rig.current().as_str(), rig.upcoming().as_str()), ("b", "c"));
    }
}

mod radio {
    use super::*;

    #[test]
    fn starts_with_the_seed_then_similar_tracks() {
        let rig = suggesting("r s");
        rig.player.start_radio(sample::track("seed"));
        assert_eq!((rig.engine.track().as_str(), rig.upcoming().as_str()), ("seed", "r s"));
        assert_eq!(rig.snapshot().context, Some(PlayContext::Radio("seed".into())));
    }

    #[test]
    fn works_on_a_remote_device() {
        let rig = Rig::remote();
        rig.radio.answer_with(Ok(sample::tracks("r s")));
        rig.player.start_radio(sample::track("seed"));
        assert_eq!(rig.remote.track(), ("seed".into(), true));
        rig.wait(1);
        assert_eq!(rig.upcoming(), "r s");
        assert_eq!(rig.snapshot().context, Some(PlayContext::Radio("seed".into())));
    }

    #[test]
    fn a_failure_is_reported_and_changes_nothing() {
        for (answer, error) in [
            (Err(PortError::Unsupported), PortError::Unsupported),
            (Ok(vec![]), PortError::NotFound),
        ] {
            let rig = Rig::in_app();
            rig.play("a b", 0);
            rig.notices();
            rig.radio.answer_with(answer);
            rig.player.start_radio(sample::track("seed"));
            assert_eq!(rig.notices(), [Notice::ActionFailed(error)]);
            assert_eq!(rig.current(), "a");
        }
    }
}
