use std::collections::HashSet;

use proptest::prelude::*;
use sillon_domain::RepeatMode;

use super::*;
use crate::{
    Output,
    playback::{PlaybackMode, SleepTimer},
    ports::{EngineEvent, MediaCommand, RemotePlayer},
    testing::QueuedJobs,
};

#[derive(Clone, Debug)]
enum Op {
    // The user and the system.
    Play { len: usize, start: usize, shuffled: Option<bool> },
    Toggle,
    Next,
    Previous,
    Seek(u64),
    Shuffle(bool),
    CycleRepeat,
    Volume(u8),
    Enqueue { count: usize, next: bool },
    Remove(usize),
    Move(usize, usize),
    Jump(usize),
    ClearManual,
    Radio,
    Mode(PlaybackMode),
    InApp(bool),
    Transfer,
    TransferHere,
    Sleep(Option<SleepTimer>),
    Media(MediaCommand),
    Reset,
    // The world.
    Time(u64),
    Jobs(usize),
    Engine(Sound),
    Device(bool),
    OtherApp,
    Network(bool),
    Lateness(usize),
}

/// What an audio engine does, honestly.
#[derive(Clone, Debug)]
enum Sound {
    Start,
    PlayFor(u64),
    NeedNext,
    /// Said late, or again after a seek.
    Paused,
    Finish,
    Fail(PortError),
}

fn any_sound() -> impl Strategy<Value = Sound> {
    prop_oneof![
        4 => Just(Sound::Start),
        2 => (0u64..200).prop_map(Sound::PlayFor),
        2 => Just(Sound::NeedNext),
        1 => Just(Sound::Paused),
        3 => Just(Sound::Finish),
        1 => prop_oneof![Just(PortError::NotFound), Just(PortError::Offline)].prop_map(Sound::Fail),
    ]
}

fn any_media_command() -> impl Strategy<Value = MediaCommand> {
    prop_oneof![
        Just(MediaCommand::Stop),
        Just(MediaCommand::FocusLost),
        Just(MediaCommand::FocusLostTransient),
        Just(MediaCommand::FocusGained),
        Just(MediaCommand::BecomingNoisy),
    ]
}

/// What can happen without leaving in-app playback.
fn any_local_op() -> BoxedStrategy<Op> {
    prop_oneof![
        3 => (0usize..6, 0usize..6, any::<Option<bool>>())
            .prop_map(|(len, start, shuffled)| Op::Play { len, start, shuffled }),
        3 => Just(Op::Toggle),
        3 => Just(Op::Next),
        2 => Just(Op::Previous),
        2 => (0u64..400).prop_map(Op::Seek),
        1 => any::<bool>().prop_map(Op::Shuffle),
        1 => Just(Op::CycleRepeat),
        1 => any::<u8>().prop_map(Op::Volume),
        2 => (0usize..4, any::<bool>()).prop_map(|(count, next)| Op::Enqueue { count, next }),
        1 => (0usize..8).prop_map(Op::Remove),
        1 => (0usize..8, 0usize..8).prop_map(|(from, to)| Op::Move(from, to)),
        1 => (0usize..8).prop_map(Op::Jump),
        1 => Just(Op::ClearManual),
        1 => Just(Op::Radio),
        1 => prop_oneof![
            Just(None),
            Just(Some(SleepTimer::EndOfTrack)),
            (0u64..20).prop_map(|delay| Some(SleepTimer::After(secs(delay)))),
        ].prop_map(Op::Sleep),
        2 => any_media_command().prop_map(Op::Media),
        1 => Just(Op::Reset),
        3 => (0u64..20).prop_map(Op::Time),
        4 => (0usize..4).prop_map(Op::Jobs),
        8 => any_sound().prop_map(Op::Engine),
    ]
    .boxed()
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        8 => any_local_op(),
        1 => prop_oneof![
            Just(PlaybackMode::Automatic),
            Just(PlaybackMode::InApp),
            Just(PlaybackMode::Remote),
        ].prop_map(Op::Mode),
        1 => any::<bool>().prop_map(Op::InApp),
        1 => Just(Op::Transfer),
        1 => Just(Op::TransferHere),
        1 => any::<bool>().prop_map(Op::Device),
        1 => Just(Op::OtherApp),
        1 => any::<bool>().prop_map(Op::Network),
        1 => (0usize..3).prop_map(Op::Lateness),
        1 => Just(Op::Engine(Sound::Fail(PortError::NativePlaybackRefused))),
    ]
}

/// A slow network, a radio that knows two tracks, and one speaker.
fn world() -> (Rig, Arc<QueuedJobs>) {
    let jobs = Arc::new(QueuedJobs::default());
    let rig = Setup { jobs: jobs.clone(), ..Setup::default() }.build();
    rig.radio.answer_with(Ok(sample::tracks("r1 r2")));
    rig.remote.add_device(sample::device("sp"));
    rig.player.set_in_app_enabled(true);
    (rig, jobs)
}

fn apply(rig: &Rig, jobs: &QueuedJobs, op: &Op) {
    let nth = |n: usize| rig.snapshot().upcoming.get(n).map(|entry| entry.id);
    let player = &rig.player;
    match op.clone() {
        Op::Play { len, start, shuffled } => {
            let tracks = (0..len).map(|i| sample::track(&format!("t{i}"))).collect();
            player.play(album(), tracks, Some(start), shuffled);
        }
        Op::Toggle => player.toggle(),
        Op::Next => player.next(),
        Op::Previous => player.previous(),
        Op::Seek(position) => player.seek(secs(position)),
        Op::Shuffle(on) => player.set_shuffled(on),
        Op::CycleRepeat => player.cycle_repeat(),
        Op::Volume(percent) => player.set_volume(percent),
        Op::Enqueue { count, next } => {
            let tracks = (0..count).map(|i| sample::track(&format!("m{i}"))).collect();
            if next { player.enqueue_next(tracks) } else { player.enqueue(tracks) }
        }
        Op::Remove(n) => _ = nth(n).map(|entry| player.remove(entry)),
        Op::Move(n, to) => _ = nth(n).map(|entry| player.move_entry(entry, to)),
        Op::Jump(n) => _ = nth(n).map(|entry| player.jump_to(entry)),
        Op::ClearManual => player.clear_manual(),
        Op::Radio => player.start_radio(sample::track("seed")),
        Op::Mode(mode) => player.set_mode(mode),
        Op::InApp(enabled) => player.set_in_app_enabled(enabled),
        Op::Transfer => player.transfer("sp".into()),
        Op::TransferHere => player.transfer_here(),
        Op::Sleep(timer) => player.set_sleep_timer(timer),
        Op::Media(command) => player.handle(command),
        Op::Reset => player.reset(),
        Op::Time(seconds) => rig.wait(seconds),
        Op::Jobs(count) => (0..count).for_each(|_| _ = jobs.run_one()),
        Op::Engine(Sound::Start) => rig.engine.start(),
        Op::Engine(Sound::PlayFor(seconds)) => rig.engine.play_for(secs(seconds)),
        Op::Engine(Sound::NeedNext) => rig.engine.need_next(),
        Op::Engine(Sound::Paused) => {
            if let Some(load) = rig.engine.load() {
                rig.engine.emit(EngineEvent::Paused { position: load.position });
            }
        }
        Op::Engine(Sound::Finish) => rig.engine.finish(),
        Op::Engine(Sound::Fail(error)) => rig.engine.fail(error),
        Op::Device(true) => rig.remote.add_device(sample::device("sp")),
        Op::Device(false) => rig.remote.remove_device(&"sp".into()),
        Op::OtherApp => _ = rig.remote.next(),
        Op::Lateness(answers) => rig.remote.answer_late(answers),
        Op::Network(up) => rig.remote.set_outage((!up).then_some(PortError::Offline)),
    }
}

fn check(snapshot: &PlaybackSnapshot) -> Result<(), TestCaseError> {
    let end = snapshot.current.as_ref().map_or(Duration::ZERO, |entry| entry.track.duration);
    prop_assert!(snapshot.position <= end, "beyond the end: {snapshot:?}");
    prop_assert_eq!(snapshot.status == PlaybackStatus::Idle, snapshot.current.is_none());
    prop_assert!(snapshot.manual_len <= snapshot.upcoming.len());
    let ids: HashSet<_> =
        snapshot.upcoming.iter().chain(&snapshot.current).map(|entry| entry.id).collect();
    let listed = snapshot.upcoming.len() + usize::from(snapshot.current.is_some());
    prop_assert_eq!(ids.len(), listed, "an entry is listed twice");
    Ok(())
}

proptest! {
    #[test]
    fn snapshots_are_always_consistent(ops in prop::collection::vec(any_op(), 0..60)) {
        let (rig, jobs) = world();
        for op in &ops {
            apply(&rig, &jobs, op);
            let snapshots = rig.snapshots();
            for snapshot in &snapshots {
                check(snapshot)?;
            }
            if let Some(last) = snapshots.last() {
                prop_assert_eq!(last, &rig.snapshot());
            }
        }
    }

    #[test]
    fn events_about_anything_at_any_time_are_harmless(
        ops in prop::collection::vec(any_op(), 0..40),
        entries in prop::collection::vec(0u64..30, 40),
        kinds in prop::collection::vec(0usize..8, 40),
    ) {
        let (rig, jobs) = world();
        for ((op, entry), kind) in ops.iter().zip(entries).zip(kinds) {
            apply(&rig, &jobs, op);
            let entry = EntryId(entry);
            rig.engine.emit(match kind {
                0 => EngineEvent::Started { entry, position: secs(500) },
                1 => EngineEvent::Position { entry, position: secs(500) },
                2 => EngineEvent::Buffering { entry },
                3 => EngineEvent::Paused { position: secs(500) },
                4 => EngineEvent::NextNeeded { entry },
                5 => EngineEvent::Finished { entry },
                6 => EngineEvent::NextFailed { entry, error: PortError::NotFound },
                _ => EngineEvent::Failed { entry, error: PortError::NotFound },
            });
            for snapshot in rig.snapshots() {
                check(&snapshot)?;
            }
        }
    }

    #[test]
    fn the_engine_plays_what_is_shown(ops in prop::collection::vec(any_local_op(), 0..60)) {
        let (rig, jobs) = world();
        for op in &ops {
            apply(&rig, &jobs, op);
            let snapshot = rig.snapshot();
            let load = rig.engine.load().filter(|load| load.playing);
            // Waiting for similar tracks is the only way to buffer with nothing loaded.
            let expected = match snapshot.status {
                PlaybackStatus::Playing => snapshot.current.as_ref().map(|entry| entry.id),
                PlaybackStatus::Buffering => {
                    load.as_ref().and(snapshot.current.as_ref()).map(|entry| entry.id)
                }
                PlaybackStatus::Idle | PlaybackStatus::Paused => None,
            };
            prop_assert_eq!(load.map(|load| load.entry), expected, "after {:?}", op);
        }
        jobs.run_all();
        if rig.status() == PlaybackStatus::Buffering {
            prop_assert!(rig.engine.is_playing(), "waiting for nothing");
        }
    }

    #[test]
    fn the_player_ends_up_agreeing_with_the_device(
        ops in prop::collection::vec(any_op(), 0..40),
    ) {
        let (rig, jobs) = world();
        rig.player.set_mode(PlaybackMode::Remote);
        for op in &ops {
            apply(&rig, &jobs, op);
        }
        // The world calms down and comes back to normal.
        rig.player.set_sleep_timer(None);
        rig.player.set_mode(PlaybackMode::Remote);
        rig.remote.set_outage(None);
        rig.remote.add_device(sample::device("sp"));
        for _ in 0..15 {
            jobs.run_all();
            rig.wait(1);
        }
        // Looks again, in case a track ended since the last time.
        for _ in 0..2 {
            rig.player.set_foreground(false);
            rig.player.set_foreground(true);
            rig.player.tick();
            jobs.run_all();
        }
        let snapshot = rig.snapshot();
        prop_assert!(matches!(snapshot.output, Output::Remote(_)));
        let (track, playing) = rig.remote.track();
        prop_assert_eq!(playing, snapshot.status == PlaybackStatus::Playing);
        if playing {
            prop_assert_eq!(track, rig.current());
            let next = rig.remote.upcoming().unwrap();
            let next: Vec<_> = next.iter().map(|track| track.id.to_string()).collect();
            let shown: Vec<_> = rig.upcoming().split_whitespace().map(String::from).collect();
            prop_assert_eq!(&next[..], &shown[..next.len()]);
        }
    }
}

#[test]
fn repeat_modes_are_all_reachable_in_any_strategy() {
    for rig in [Rig::in_app(), Rig::remote()] {
        rig.play("a b", 0);
        for expected in [RepeatMode::All, RepeatMode::One, RepeatMode::Off] {
            rig.player.cycle_repeat();
            assert_eq!(rig.snapshot().repeat, expected);
        }
    }
}
