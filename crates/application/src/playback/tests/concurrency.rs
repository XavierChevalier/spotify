//! The player can be called from anywhere, including from what it calls.

use std::sync::OnceLock;

use parking_lot::Mutex;

use super::*;
use crate::ports::MediaCommand;

/// What the listener of [`talkative`] does with each event.
type Reaction = fn(&Player, &AppEvent);

/// A rig whose event sink calls the player back.
fn talkative(reaction: Reaction) -> Rig {
    let player: Arc<OnceLock<Player>> = Arc::default();
    let listener = Arc::clone(&player);
    let sink: EventSink = Arc::new(move |event| {
        if let Some(player) = listener.get() {
            reaction(player, &event);
        }
    });
    let rig = Setup { events: Some(sink), ..Setup::default() }.build();
    rig.player.set_in_app_enabled(true);
    rig.remote.add_device(sample::device("sp"));
    player.set(rig.player.clone()).expect("set once");
    rig
}

#[test]
fn a_listener_can_command_the_player() {
    let rig = talkative(|player, event| {
        if let AppEvent::Playback(snapshot) = event
            && current(snapshot) != "c"
        {
            player.next();
        }
    });
    rig.play("a b c d", 0);
    assert_eq!((rig.current().as_str(), rig.engine.track().as_str()), ("c", "c"));
}

#[test]
fn a_listener_can_ask_for_slow_things() {
    let rig = talkative(|player, event| {
        if matches!(event, AppEvent::Notice(Notice::SwitchedToRemote)) {
            let again = player.clone();
            player.devices(move |devices| again.transfer(devices.unwrap()[0].id.clone()));
            player.pause();
        }
    });
    rig.play("a b", 0);
    rig.engine.fail(PortError::NativePlaybackRefused);
    assert_eq!((rig.status(), rig.remote.track().1), (PlaybackStatus::Paused, false));
}

#[test]
fn listeners_hear_everything_in_order() {
    static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let rig = talkative(|player, event| {
        if let AppEvent::Playback(snapshot) = event {
            // Reacts before taking note: what follows must wait for this call to return.
            if current(snapshot) == "a" {
                player.next();
                player.pause();
            }
            HEARD.lock().push(format!("{} {:?}", current(snapshot), snapshot.status));
        }
    });
    rig.player.play(album(), sample::tracks("a b"), None, None);
    assert_eq!(*HEARD.lock(), ["a Buffering", "b Buffering", "b Paused"]);
}

#[test]
fn an_engine_that_answers_during_the_call_is_heard() {
    let rig = Rig::in_app();
    rig.engine.break_down(Some(PortError::NotFound));
    rig.player.play(album(), sample::tracks("a b c d e"), None, None);
    assert_eq!((rig.current().as_str(), rig.status()), ("c", PlaybackStatus::Paused));
    assert_eq!(rig.notices().len(), 3);
}

#[test]
fn an_account_refused_during_the_call_ends_up_on_the_device() {
    let rig = Rig::in_app();
    rig.remote.add_device(sample::device("sp"));
    rig.engine.break_down(Some(PortError::NativePlaybackRefused));
    rig.player.play(album(), sample::tracks("a b"), Some(1), None);
    assert_eq!((rig.remote.track(), rig.status()), (("b".into(), true), PlaybackStatus::Playing));
}

#[test]
fn threads_can_share_a_player() {
    let last: Arc<Mutex<Option<Arc<PlaybackSnapshot>>>> = Arc::default();
    let heard = Arc::clone(&last);
    let sink: EventSink = Arc::new(move |event| {
        if let AppEvent::Playback(snapshot) = event {
            *heard.lock() = Some(snapshot);
        }
    });
    let rig = Setup { events: Some(sink), ..Setup::default() }.build();
    rig.player.set_in_app_enabled(true);
    rig.play("a b c d e f", 0);
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let rig = &rig;
            scope.spawn(move || {
                for step in 0..200 {
                    match (thread + step) % 6 {
                        0 => rig.player.next(),
                        1 => rig.player.previous(),
                        2 => rig.player.toggle(),
                        3 => rig.engine.start(),
                        4 => rig.player.enqueue(sample::tracks("x")),
                        _ => rig.player.handle(MediaCommand::FocusLostTransient),
                    }
                }
            });
        }
    });
    assert_eq!(*last.lock(), Some(rig.snapshot()), "the last event tells the final state");
    let playing = matches!(rig.status(), PlaybackStatus::Playing | PlaybackStatus::Buffering);
    assert_eq!(rig.engine.is_playing(), playing, "the engine heard commands in the same order");
    if playing {
        assert_eq!(rig.engine.track(), rig.current());
    }
}
