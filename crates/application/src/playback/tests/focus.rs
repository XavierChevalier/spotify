use super::*;
use crate::ports::MediaCommand::{
    self, BecomingNoisy, FocusGained, FocusLost, FocusLostTransient, Pause, Play, TogglePlay,
};

/// Whether `a` is playing after these commands, sent while it plays.
fn plays_after(commands: &[MediaCommand]) -> bool {
    let rig = Rig::in_app();
    rig.play("a", 0);
    for command in commands {
        rig.player.handle(*command);
    }
    assert_eq!(rig.engine.is_playing(), rig.status() == PlaybackStatus::Playing);
    rig.engine.is_playing()
}

#[test]
fn sound_stops_when_another_app_needs_the_output_and_returns_only_if_it_was_a_loan() {
    for (commands, plays) in [
        (vec![FocusLostTransient], false),
        (vec![FocusLostTransient, FocusGained], true),
        (vec![FocusLost], false),
        (vec![FocusLost, FocusGained], false),
        (vec![BecomingNoisy], false),
        (vec![BecomingNoisy, FocusGained], false),
        (vec![FocusLostTransient, BecomingNoisy, FocusGained], false),
        (vec![FocusLostTransient, FocusLost, FocusGained], false),
        (vec![FocusLostTransient, FocusLostTransient, FocusGained], true),
        // What the user decides wins.
        (vec![Pause, FocusLostTransient, FocusGained], false),
        (vec![FocusLostTransient, Pause, FocusGained], false),
        (vec![FocusLostTransient, Play], true),
        (vec![FocusLostTransient, Play, Pause, FocusGained], false),
        (vec![FocusLostTransient, TogglePlay, TogglePlay, FocusGained], false),
    ] {
        assert_eq!(plays_after(&commands), plays, "{commands:?}");
    }
}

#[test]
fn a_track_that_is_still_loading_is_interrupted_too() {
    let rig = Rig::in_app();
    rig.player.play(album(), sample::tracks("a"), None, None);
    rig.player.handle(FocusLostTransient);
    assert!(!rig.engine.is_playing());
    rig.player.handle(FocusGained);
    assert!(rig.engine.is_playing());
}

#[test]
fn a_sleep_timer_that_ends_during_an_interruption_is_final() {
    let rig = Rig::in_app();
    rig.play("a", 0);
    rig.player.set_sleep_timer(Some(crate::playback::SleepTimer::After(secs(5))));
    rig.player.handle(FocusLostTransient);
    rig.wait(6);
    rig.player.handle(FocusGained);
    assert_eq!(rig.status(), PlaybackStatus::Paused);
}

#[test]
fn a_device_in_another_room_does_not_care_about_the_phone() {
    for command in [FocusLostTransient, FocusLost, BecomingNoisy] {
        let rig = Rig::remote();
        rig.play("a", 0);
        rig.player.handle(command);
        assert_eq!((rig.status(), rig.remote.track().1), (PlaybackStatus::Playing, true));
    }
}
