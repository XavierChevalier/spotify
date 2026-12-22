//! The engine step by step, without threads: jobs run when the test says so, and the sound card
//! asks for samples when the test does.

use std::{io, sync::Arc, thread, time::Duration};

use crossbeam_channel::{Receiver, Sender, TryRecvError, unbounded};
use parking_lot::Mutex;
use proptest::prelude::*;
use sillon_application::{
    ports::{
        AudioEngine, AudioSettings, EngineEvent, EngineEventSink, PortError, StreamFormat,
        TrackStream,
    },
    testing::QueuedJobs,
};
use sillon_domain::EntryId;

use super::{
    Engine,
    core::{Core, Message, Outside},
};
use crate::{
    output::MemoryOutput,
    pcm::{MIX_RATE, duration_of, frames_in},
    test_support::{FakeStreams, FlakySource, left, max_difference, peak, rms, sine, sine_at, wav},
};

const SECOND: usize = MIX_RATE as usize;
/// Frames the device asks for at a time: 10 ms.
const CALLBACK: usize = 441;
const FADE: Duration = Duration::from_millis(20);

struct Rig {
    core: Core,
    commands: Sender<Message>,
    speaker: MemoryOutput,
    streams: Arc<FakeStreams>,
    jobs: Arc<QueuedJobs>,
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

impl Rig {
    fn new() -> Self {
        Self::at_rate(MIX_RATE)
    }

    fn at_rate(rate: u32) -> Self {
        let speaker = MemoryOutput::new(rate);
        let streams = Arc::new(FakeStreams::default());
        let jobs = Arc::new(QueuedJobs::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let (commands, inbox) = unbounded();
        let outside = Outside {
            streams: Arc::clone(&streams) as _,
            jobs: Arc::clone(&jobs) as _,
            device: Box::new(speaker.clone()),
            events: Arc::new(move |event| recorded.lock().push(event)),
        };
        let core = Core::new(outside, commands.clone(), inbox);
        Self { core, commands, speaker, streams, jobs, events }
    }

    /// Gives commands without letting the engine act.
    fn send(&mut self, commands: impl IntoIterator<Item = Message>) {
        for command in commands {
            self.commands.send(command).unwrap();
        }
    }

    /// The engine acts, but the network does not answer.
    fn tell(&mut self, command: Message) {
        self.send([command]);
        self.core.step();
    }

    /// The network answers everything that was asked.
    fn settle(&mut self) {
        self.core.step();
        while self.jobs.run_one() {
            self.core.step();
        }
    }

    /// Loads and starts a track, up to the moment the device runs.
    fn start(&mut self, id: u64) {
        self.tell(load(id));
        self.settle();
    }

    /// Lets the device play. The network is fast.
    fn play_frames(&mut self, frames: usize) -> Vec<f32> {
        let mut heard = Vec::new();
        while heard.len() < frames * 2 {
            heard.extend(self.speaker.pull(CALLBACK.min(frames - heard.len() / 2)));
            self.settle();
        }
        heard
    }

    fn play_ms(&mut self, ms: usize) -> Vec<f32> {
        self.play_frames(SECOND * ms / 1_000)
    }

    fn take_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events.lock())
    }

    /// Events other than the regular positions.
    fn milestones(&mut self) -> Vec<EngineEvent> {
        let mut events = self.take_events();
        events.retain(|event| !matches!(event, EngineEvent::Position { .. }));
        events
    }
}

fn load_at(id: u64, position: Duration, play: bool) -> Message {
    Message::Load { entry: EntryId(id), track: track_id(id).as_str().into(), position, play }
}

fn load(id: u64) -> Message {
    load_at(id, Duration::ZERO, true)
}

fn prepare(id: u64) -> Message {
    Message::Prepare(Some((EntryId(id), track_id(id).as_str().into())))
}

fn track_id(id: u64) -> String {
    format!("track{id}")
}

fn started(id: u64, position: Duration) -> EngineEvent {
    EngineEvent::Started { entry: EntryId(id), position }
}

fn buffering(id: u64) -> EngineEvent {
    EngineEvent::Buffering { entry: EntryId(id) }
}

fn finished(id: u64) -> EngineEvent {
    EngineEvent::Finished { entry: EntryId(id) }
}

fn next_needed(id: u64) -> EngineEvent {
    EngineEvent::NextNeeded { entry: EntryId(id) }
}

fn failed(id: u64, error: PortError) -> EngineEvent {
    EngineEvent::Failed { entry: EntryId(id), error }
}

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// The first callback of a track.
const FIRST: Duration = ms(10);

fn quiet(samples: &[f32]) -> bool {
    samples.iter().all(|sample| *sample == 0.0)
}

fn fade_frames() -> usize {
    frames_in(FADE, MIX_RATE) as usize + 1
}

// --- Loading -------------------------------------------------------------------------------

#[test]
fn a_track_is_heard_as_recorded_once_it_is_loaded() {
    let mut rig = Rig::new();
    let tone = sine(440.0, 0.5, SECOND);
    rig.streams.add_samples("track1", tone.clone());
    rig.tell(load(1));
    assert_eq!(rig.take_events(), [buffering(1)]);
    assert_eq!(rig.speaker.opened(), 0, "nothing to play yet");
    rig.settle();
    assert!(rig.speaker.is_running());
    assert!(rig.take_events().is_empty(), "nothing was heard yet");

    let heard = rig.play_frames(SECOND);
    let from = 2 * fade_frames();
    assert_eq!(heard[from..], tone[from..]);
    assert_eq!(rig.take_events()[0], started(1, FIRST));
}

#[test]
fn a_track_can_start_in_the_middle_and_paused() {
    let mut rig = Rig::new();
    let tone = sine(440.0, 0.5, 2 * SECOND);
    rig.streams.add_samples("track1", tone.clone());
    rig.tell(load_at(1, ms(1_000), false));
    rig.settle();
    assert_eq!(rig.take_events(), [EngineEvent::Paused { position: ms(1_000) }]);
    assert!(!rig.speaker.is_running());

    rig.tell(Message::Play);
    let heard = rig.play_ms(500);
    let from = 2 * fade_frames();
    assert_eq!(heard[from..], tone[2 * SECOND..][..SECOND][from..]);
    assert_eq!(rig.milestones(), [started(1, ms(1_010)), next_needed(1)]);
}

#[test]
fn a_refused_key_is_reported_as_such_and_leaves_the_device_alone() {
    let mut rig = Rig::new();
    rig.streams.add("track1", || Err(PortError::NativePlaybackRefused));
    rig.start(1);
    assert_eq!(rig.take_events(), [buffering(1), failed(1, PortError::NativePlaybackRefused)]);
    assert_eq!(rig.speaker.opened(), 0);
    rig.tell(Message::Play);
    assert!(rig.take_events().is_empty(), "nothing is loaded any more");
}

#[test]
fn skipping_quickly_only_opens_and_plays_the_last_track() {
    let mut rig = Rig::new();
    for id in 1..=5 {
        rig.streams.add_samples(&track_id(id), sine(440.0, 0.5, SECOND));
    }
    rig.send([load(1), load(2)]);
    rig.tell(load(3));
    rig.tell(load(4));
    rig.tell(load(5));
    rig.settle();
    rig.play_ms(100);
    assert_eq!(rig.streams.opened(), ["track5"]);
    assert_eq!(rig.milestones().last(), Some(&next_needed(5)));
}

#[test]
fn a_track_that_opens_after_being_skipped_is_dropped() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.9; 2 * SECOND]);
    rig.streams.add_samples("track2", vec![0.1; 2 * SECOND]);
    rig.tell(load(1));
    rig.jobs.run_one();
    // The answer for track 1 is waiting when the user skips to track 2.
    rig.send([load(2)]);
    rig.settle();
    assert!(peak(&rig.play_ms(500)) <= 0.1);
    assert_eq!(rig.milestones(), [buffering(1), buffering(2), started(2, FIRST), next_needed(2)]);
}

#[test]
fn loading_another_track_fades_the_current_one_out() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 4 * SECOND]);
    rig.streams.add_samples("track2", vec![-0.5; 4 * SECOND]);
    rig.start(1);
    rig.play_ms(500);
    rig.tell(load(2));
    let heard = left(&rig.play_ms(500));
    let steepest = heard.windows(2).fold(0.0_f32, |max, w| max.max((w[1] - w[0]).abs()));
    assert!(steepest < 0.001, "{steepest}");
    assert_eq!(heard.last(), Some(&-0.5));
}

// --- What follows --------------------------------------------------------------------------

/// Plays two halves of a tone one after the other and returns what was heard.
fn play_halves(rate: u32, cut: usize) -> (Vec<f32>, Rig) {
    let mut rig = Rig::at_rate(rate);
    let tone = sine(441.7, 0.5, SECOND);
    rig.streams.add_samples("track1", &tone[..cut * 2]);
    rig.streams.add_samples("track2", &tone[cut * 2..]);
    rig.send([load(1), prepare(2)]);
    rig.settle();
    let heard = rig.play_frames(rate as usize);
    (heard, rig)
}

#[test]
fn tracks_follow_each_other_without_a_gap() {
    for rate in [44_100, 48_000] {
        let (heard, mut rig) = play_halves(rate, 20_001);
        let whole = sine_at(rate, 441.7, 0.5, rate as usize);
        let edges = 2 * 1_000..2 * (rate as usize - 1_000);
        let error = max_difference(&heard[edges.clone()], &whole[edges]);
        assert!(error < 2e-4, "{error} at {rate} Hz");
        rig.play_ms(20);
        let milestones = rig.milestones();
        assert!(
            matches!(milestones[..], [
                EngineEvent::Buffering { entry: EntryId(1) },
                EngineEvent::Started { entry: EntryId(1), .. },
                EngineEvent::NextNeeded { entry: EntryId(1) },
                EngineEvent::Started { entry: EntryId(2), position },
                EngineEvent::NextNeeded { entry: EntryId(2) },
                EngineEvent::Finished { entry: EntryId(2) },
            ] if position <= FIRST),
            "{milestones:?}"
        );
    }
}

#[test]
fn a_track_that_opens_at_the_last_moment_is_still_joined_without_a_gap() {
    let rate = 48_000;
    let mut rig = Rig::at_rate(rate);
    let tone = sine(441.7, 0.5, SECOND);
    let cut = SECOND / 2;
    rig.streams.add_samples("track1", &tone[..cut * 2]);
    rig.streams.add_samples("track2", &tone[cut * 2..]);
    rig.start(1);
    rig.tell(prepare(2));
    // Until the mixer has nothing more to do but wait, 200 ms before the joint.
    let mut heard = Vec::new();
    for _ in 0..30 {
        heard.extend(rig.speaker.pull(480));
        rig.core.step();
    }
    rig.settle();
    heard.extend(rig.play_frames(600 * 48));
    let whole = sine_at(rate, 441.7, 0.5, rate as usize);
    let range = 2 * 1_000..2 * 40_000;
    let error = max_difference(&heard[range.clone()], &whole[range]);
    assert!(error < 2e-4, "{error}");
}

#[test]
fn the_next_track_starts_for_the_user_when_it_is_heard_not_when_it_is_mixed() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; 2 * SECOND]);
    rig.streams.add_samples("track2", vec![0.2; 2 * SECOND]);
    rig.send([load(1), prepare(2)]);
    rig.settle();
    rig.play_ms(990);
    // By now the mixer is well into track 2.
    assert!(!rig.take_events().contains(&started(2, FIRST)));
    rig.play_ms(20);
    assert_eq!(rig.milestones()[0], started(2, FIRST));
}

#[test]
fn a_crossfade_announces_the_next_track_when_it_becomes_audible() {
    let mut rig = Rig::new();
    let crossfade = ms(1_000);
    rig.streams.add_samples("track1", sine(440.0, 0.4, 4 * SECOND));
    rig.streams.add_samples("track2", sine(660.0, 0.4, 4 * SECOND));
    rig.send([
        Message::Configure(AudioSettings { crossfade, ..AudioSettings::default() }),
        load(1),
        prepare(2),
    ]);
    rig.settle();
    rig.play_ms(3_000);
    rig.take_events();
    let overlap = rig.play_ms(1_000);
    assert_eq!(rig.milestones()[0], started(2, FIRST));
    let level = 20.0 * (rms(&overlap) / rms(&sine(440.0, 0.4, SECOND))).log10();
    assert!(level.abs() < 0.3, "{level} dB");
    rig.play_ms(3_010);
    assert_eq!(rig.milestones(), [finished(2)]);
}

#[test]
fn the_next_track_is_asked_for_twenty_seconds_before_it_is_needed() {
    for crossfade in [0, 6] {
        let mut rig = Rig::new();
        rig.streams.add_samples("track1", vec![0.1; 2 * 30 * SECOND]);
        rig.send([
            Message::Configure(AudioSettings {
                crossfade: Duration::from_secs(crossfade),
                ..AudioSettings::default()
            }),
            load_at(1, Duration::from_secs(8 - crossfade), true),
        ]);
        rig.settle();
        rig.play_ms(1_900);
        assert_eq!(rig.milestones().len(), 2, "started and nothing more");
        rig.play_ms(400);
        assert_eq!(rig.milestones(), [next_needed(1)]);
        rig.play_ms(500);
        assert!(rig.milestones().is_empty(), "asked once");
    }
}

#[test]
fn the_last_declaration_wins() {
    let mut rig = Rig::new();
    for (id, level) in [(1, 0.1), (2, 0.2), (3, 0.3)] {
        rig.streams.add_samples(&track_id(id), vec![level; SECOND]);
    }
    rig.start(1);
    rig.tell(prepare(2));
    rig.settle();
    rig.tell(prepare(3));
    rig.settle();
    let heard = rig.play_ms(1_000);
    assert_eq!(heard.last(), Some(&0.3));

    rig.start(1);
    rig.tell(prepare(2));
    rig.tell(Message::Prepare(None));
    rig.settle();
    rig.play_ms(600);
    assert_eq!(rig.milestones().last(), Some(&finished(1)));
}

#[test]
fn a_track_can_follow_itself() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; SECOND]);
    rig.send([load(1), prepare(1)]);
    rig.settle();
    rig.play_ms(1_100);
    let events = rig.milestones();
    let starts = events.iter().filter(|event| matches!(event, EngineEvent::Started { .. }));
    assert_eq!(starts.count(), 2);
    let asked = events.iter().filter(|event| **event == next_needed(1));
    assert_eq!(asked.count(), 2);
}

#[test]
fn skipping_to_the_prepared_track_does_not_open_it_again() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; 4 * SECOND]);
    rig.streams.add_samples("track2", vec![0.2; 4 * SECOND]);
    rig.send([load(1), prepare(2)]);
    rig.settle();
    rig.play_ms(100);
    rig.take_events();
    rig.tell(load(2));
    let heard = rig.play_ms(100);
    assert_eq!(heard.last(), Some(&0.2));
    let milestones = rig.milestones();
    assert!(
        matches!(milestones[..], [
            EngineEvent::Started { entry: EntryId(2), position },
            EngineEvent::NextNeeded { entry: EntryId(2) },
        ] if position <= FIRST),
        "it never buffers: {milestones:?}"
    );
    assert_eq!(rig.streams.opened(), ["track1", "track2"]);
}

#[test]
fn an_unplayable_next_track_is_reported_while_the_current_one_goes_on() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; 2 * SECOND]);
    rig.start(1);
    rig.play_ms(100);
    rig.take_events();
    rig.tell(prepare(2));
    rig.settle();
    let error = PortError::NotFound;
    assert_eq!(rig.take_events(), [EngineEvent::NextFailed { entry: EntryId(2), error }]);
    rig.play_ms(920);
    assert_eq!(rig.milestones(), [finished(1)]);
}

#[test]
fn a_next_track_late_to_open_is_waited_for() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; SECOND]);
    rig.streams.add_samples("track2", vec![0.2; SECOND]);
    rig.start(1);
    rig.tell(prepare(2));
    for _ in 0..60 {
        rig.speaker.pull(CALLBACK);
        rig.core.step();
    }
    assert_eq!(rig.milestones().last(), Some(&buffering(1)));
    rig.play_ms(20);
    assert_eq!(rig.milestones(), [started(2, FIRST), next_needed(2)]);
}

#[test]
fn a_change_of_mind_just_before_the_end_is_respected() {
    let mut rig = Rig::new();
    for (id, level) in [(1, 0.1), (2, 0.2), (3, 0.3)] {
        rig.streams.add_samples(&track_id(id), vec![level; 2 * SECOND]);
    }
    rig.send([load(1), prepare(2)]);
    rig.settle();
    rig.play_ms(900);
    rig.take_events();
    // Track 2 is already in the buffer, but not heard yet.
    rig.tell(prepare(3));
    let heard = rig.play_ms(300);
    assert!(!heard.contains(&0.2));
    assert_eq!(heard.last(), Some(&0.3));
    let last = rig.milestones();
    assert!(
        matches!(last[..], [.., EngineEvent::Started { entry: EntryId(3), .. }, _]),
        "{last:?}"
    );
}

// --- Time ----------------------------------------------------------------------------------

#[test]
fn the_position_is_what_was_heard_and_comes_four_times_a_second() {
    for rate in [44_100, 48_000] {
        let mut rig = Rig::at_rate(rate);
        rig.streams.add_samples("track1", vec![0.1; 2 * 4 * SECOND]);
        rig.start(1);
        let mut reports = 0;
        let mut played = 0;
        for _ in 0..300 {
            rig.speaker.pull(CALLBACK);
            played += CALLBACK as u64;
            rig.settle();
            for event in rig.take_events() {
                if let EngineEvent::Position { position, .. } = event {
                    reports += 1;
                    let heard = duration_of(played, rate);
                    assert!(position.abs_diff(heard) < ms(1), "{position:?} vs {heard:?}");
                }
            }
        }
        let seconds = played as f64 / f64::from(rate);
        assert!((3.5..=4.1).contains(&(f64::from(reports) / seconds)), "{reports} at {rate}");
    }
}

#[test]
fn a_pause_fades_out_stops_the_device_and_loses_nothing() {
    let mut rig = Rig::new();
    let ramp: Vec<f32> = (0..4 * SECOND).map(|i| (i / 2) as f32 / (2 * SECOND) as f32).collect();
    rig.streams.add_samples("track1", ramp.clone());
    rig.start(1);
    rig.play_ms(500);
    rig.take_events();
    rig.tell(Message::Pause);
    assert_eq!(rig.take_events(), [EngineEvent::Paused { position: ms(500) }]);
    let fading = rig.play_ms(40);
    assert!(fading[0] > 0.2 && quiet(&fading[2 * fade_frames()..]));
    assert!(!rig.speaker.is_running());

    rig.tell(Message::Play);
    assert!(rig.speaker.is_running());
    let heard = rig.play_ms(200);
    let resumed_at = SECOND / 2 + fade_frames() - 1;
    let offset = 2 * fade_frames();
    assert_eq!(heard[offset..], ramp[2 * resumed_at..][..heard.len()][offset..]);
    assert_eq!(rig.milestones(), [started(1, ms(530))]);
}

#[test]
fn a_track_paused_while_loading_does_not_start_by_itself() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 2 * SECOND]);
    rig.tell(load(1));
    rig.tell(Message::Pause);
    rig.settle();
    assert_eq!(rig.take_events(), [buffering(1), EngineEvent::Paused { position: ms(0) }]);
    assert!(!rig.speaker.is_running());
    rig.tell(Message::Play);
    assert!(peak(&rig.play_ms(100)) > 0.4);
}

#[test]
fn a_seek_is_heard_at_once() {
    let mut rig = Rig::new();
    let tone = sine(440.0, 0.5, 4 * SECOND);
    rig.streams.add_samples("track1", tone.clone());
    rig.start(1);
    rig.play_ms(500);
    rig.take_events();
    rig.tell(Message::Seek(ms(2_000)));
    let heard = rig.play_ms(500);
    // The old position fades out, then the new one fades in.
    let settled = 2 * 2 * fade_frames();
    let new = &tone[2 * 2 * SECOND..];
    let start = (0..2 * fade_frames())
        .find(|start| {
            let expected = &new[settled - 2 * start..][..200];
            max_difference(&heard[settled..][..200], expected) < 1e-6
        })
        .expect("the audio at two seconds");
    assert_eq!(heard[settled..], new[settled - 2 * start..][..heard.len() - settled]);
    let milestones = rig.milestones();
    assert!(
        matches!(milestones.last(), Some(EngineEvent::Started { position, .. })
            if *position > ms(2_000) && *position < ms(2_030)),
        "{milestones:?}"
    );
}

#[test]
fn a_track_lost_while_it_leaves_does_not_hold_the_next_one() {
    let mut rig = Rig::new();
    rig.streams.add("track1", || {
        let bytes = wav(&vec![0.4; 2 * 10 * SECOND], 2, MIX_RATE);
        let error = || io::Error::other(PortError::Offline);
        Ok(TrackStream {
            source: Box::new(FlakySource::new(bytes, 9 * 8 * SECOND, error)),
            format: StreamFormat::Wav,
            normalization_gain_db: None,
        })
    });
    rig.streams.add_samples("track2", vec![0.1; 6 * SECOND]);
    rig.send([
        Message::Configure(AudioSettings { crossfade: ms(2_000), ..AudioSettings::default() }),
        load(1),
        prepare(2),
    ]);
    rig.settle();
    rig.play_ms(14_500);
    let milestones = rig.milestones();
    assert!(milestones.contains(&started(2, FIRST)), "{milestones:?}");
    assert_eq!(milestones.last(), Some(&finished(2)), "{milestones:?}");
}

#[test]
fn a_seek_during_a_crossfade_ends_it() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.4; 4 * SECOND]);
    rig.streams.add_samples("track2", vec![0.1; 4 * SECOND]);
    rig.send([
        Message::Configure(AudioSettings { crossfade: ms(1_000), ..AudioSettings::default() }),
        load(1),
        prepare(2),
    ]);
    rig.settle();
    rig.play_ms(1_300);
    assert_eq!(rig.milestones().last(), Some(&next_needed(2)));
    rig.tell(Message::Seek(ms(500)));
    let heard = rig.play_ms(500);
    let settled = &heard[4 * fade_frames()..];
    assert_eq!(settled, vec![0.1; settled.len()]);
}

#[test]
fn audio_read_for_the_old_position_is_not_heard_after_a_seek() {
    let mut rig = Rig::new();
    let mut samples = vec![0.1; 2 * 4 * SECOND];
    samples.resize(2 * 8 * SECOND, 0.3);
    rig.streams.add_samples("track1", samples);
    rig.tell(load(1));
    // The start of the track is on its way when the user moves.
    rig.jobs.run_one();
    rig.send([Message::Seek(ms(6_000))]);
    rig.settle();
    let heard = rig.play_ms(1_000);
    assert_eq!(heard[2 * fade_frames()..], vec![0.3; heard.len()][2 * fade_frames()..]);
    rig.tell(Message::Seek(ms(1_000)));
    // A block read ahead is on its way when the user moves again.
    rig.tell(Message::Seek(ms(5_000)));
    let heard = rig.play_ms(1_000);
    assert!(!heard[4 * fade_frames()..].contains(&0.1));
}

#[test]
fn a_seek_while_paused_stays_silent() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 8 * SECOND]);
    rig.start(1);
    rig.play_ms(300);
    rig.tell(Message::Pause);
    rig.play_ms(50);
    rig.take_events();
    rig.tell(Message::Seek(ms(3_000)));
    rig.settle();
    assert_eq!(rig.take_events(), [EngineEvent::Paused { position: ms(3_000) }]);
    assert!(!rig.speaker.is_running());
    rig.tell(Message::Play);
    rig.play_ms(100);
    let milestones = rig.milestones();
    assert!(
        matches!(milestones.last(), Some(EngineEvent::Started { position, .. })
            if *position > ms(3_000) && *position <= ms(3_020)),
        "{milestones:?}"
    );
}

#[test]
fn a_seek_past_the_end_finishes_the_track() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 4 * SECOND]);
    rig.start(1);
    rig.play_ms(100);
    rig.tell(Message::Seek(Duration::from_hours(1)));
    rig.settle();
    rig.play_ms(100);
    assert_eq!(rig.milestones().last(), Some(&finished(1)));
}

#[test]
fn a_seek_applies_to_the_track_being_heard_even_if_the_next_one_is_mixed() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.1; 4 * SECOND]);
    let next: Vec<f32> = (0..4 * SECOND).map(|i| 0.2 + (i / 2) as f32 * 1e-6).collect();
    rig.streams.add_samples("track2", next.clone());
    rig.send([load(1), prepare(2)]);
    rig.settle();
    rig.play_ms(1_900);
    rig.take_events();
    rig.tell(Message::Seek(ms(1_000)));
    let heard = rig.play_ms(500);
    assert!(peak(&heard) <= 0.1);
    let milestones = rig.milestones();
    let Some(EngineEvent::Started { entry: EntryId(1), position }) = milestones.get(1) else {
        panic!("{milestones:?}");
    };
    assert!(*position < ms(1_030));
    let heard = rig.play_ms(600);
    let joint = heard.iter().position(|sample| *sample > 0.1).unwrap();
    assert_eq!(heard[joint..], next[..heard.len() - joint], "track 2 is played from its start");
    let milestones = rig.milestones();
    assert!(
        matches!(milestones[0], EngineEvent::Started { entry: EntryId(2), .. }),
        "{milestones:?}"
    );
}

#[test]
fn stopping_fades_out_and_forgets_everything() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 4 * SECOND]);
    rig.send([load(1), prepare(1)]);
    rig.settle();
    rig.play_ms(500);
    rig.take_events();
    rig.tell(Message::Stop);
    let heard = rig.play_ms(100);
    assert!(heard[0] > 0.4 && quiet(&heard[2 * fade_frames()..]));
    assert!(!rig.speaker.is_running());
    rig.tell(Message::Play);
    rig.tell(Message::Seek(ms(100)));
    rig.tell(prepare(1));
    rig.settle();
    assert!(rig.take_events().is_empty());
}

#[test]
fn the_volume_is_perceptual_and_applies_at_once() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.8; 8 * SECOND]);
    rig.tell(Message::SetVolume(0.5));
    rig.start(1);
    assert!((rig.play_ms(100).last().unwrap() - 0.1).abs() < 1e-6);
    rig.tell(Message::SetVolume(2.0));
    assert!((rig.play_ms(30).last().unwrap() - 0.8).abs() < 1e-6);
    rig.tell(Message::SetVolume(0.0));
    assert_eq!(rig.play_ms(30).last(), Some(&0.0));
}

// --- Trouble -------------------------------------------------------------------------------

#[test]
fn a_slow_network_interrupts_the_track_but_loses_nothing() {
    let mut rig = Rig::new();
    let tone = sine(440.0, 0.5, 10 * SECOND);
    rig.streams.add_samples("track1", tone.clone());
    rig.tell(load(1));
    rig.jobs.run_one();
    rig.core.step();
    let mut heard = Vec::new();
    for _ in 0..100 {
        heard.extend(rig.speaker.pull(CALLBACK));
        rig.core.step();
    }
    assert_eq!(rig.milestones(), [buffering(1), started(1, FIRST), next_needed(1), buffering(1)]);
    let cut = heard.iter().rposition(|sample| *sample != 0.0).unwrap() / 2 + 1;
    assert_eq!(heard[4_000..cut * 2], tone[4_000..cut * 2]);

    // Silence until the network answers, then the very next sample.
    let resumed = rig.play_ms(500);
    let silence = resumed.iter().position(|sample| *sample != 0.0).unwrap() / 2;
    let continues_after = |silence: usize| {
        let settled = 2 * (silence + fade_frames());
        let expected = &tone[2 * (cut + fade_frames())..][..resumed.len() - settled];
        resumed[settled..] == *expected
    };
    // The first sample of a fade-in is silent.
    assert!(continues_after(silence) || continues_after(silence.saturating_sub(1)));
    let cut_at = duration_of(cut as u64, MIX_RATE);
    let milestones = rig.milestones();
    assert!(
        matches!(milestones[..], [EngineEvent::Started { position, .. }]
            if position > cut_at && position <= cut_at + FIRST),
        "{milestones:?}"
    );
}

#[test]
fn a_lost_connection_ends_the_track_after_what_was_read() {
    let mut rig = Rig::new();
    rig.streams.add("track1", || {
        let bytes = wav(&vec![0.5; 2 * 10 * SECOND], 2, MIX_RATE);
        let error = || io::Error::other(PortError::Offline);
        Ok(TrackStream {
            source: Box::new(FlakySource::new(bytes, 8 * SECOND, error)),
            format: StreamFormat::Wav,
            normalization_gain_db: None,
        })
    });
    rig.start(1);
    let heard = rig.play_ms(2_000);
    let audible = heard.iter().filter(|sample| **sample > 0.0).count() / 2;
    assert!(audible > SECOND * 9 / 10, "{audible} frames");
    assert_eq!(rig.milestones().last(), Some(&failed(1, PortError::Offline)));
    assert!(!rig.speaker.is_running());
}

#[test]
fn another_output_device_takes_over_where_the_first_one_stopped() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", sine(440.0, 0.5, 4 * SECOND));
    rig.start(1);
    rig.play_ms(1_000);
    rig.take_events();
    rig.speaker.switch_device(48_000);
    rig.settle();
    assert_eq!(rig.speaker.opened(), 2);
    let heard = rig.play_frames(48_000);
    let expected = &sine_at(48_000, 440.0, 0.5, 4 * 48_000)[2 * 48_000..];
    let range = 2 * 1_000..2 * 47_000;
    assert!(max_difference(&heard[range.clone()], &expected[range]) < 2e-3);
    let milestones = rig.milestones();
    assert!(
        matches!(milestones[..], [EngineEvent::Buffering { .. }, EngineEvent::Started { position, .. }]
            if position > ms(1_000) && position <= ms(1_011)),
        "{milestones:?}"
    );
}

#[test]
fn a_device_lost_while_paused_is_only_opened_again_to_play() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 8 * SECOND]);
    rig.start(1);
    rig.play_ms(500);
    rig.tell(Message::Pause);
    rig.play_ms(50);
    rig.speaker.switch_device(MIX_RATE);
    rig.settle();
    assert_eq!(rig.speaker.opened(), 1);
    rig.tell(Message::Play);
    assert!(peak(&rig.play_ms(100)) > 0.4);
    assert_eq!(rig.speaker.opened(), 2);
}

#[test]
fn without_any_output_device_the_track_fails() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 2 * SECOND]);
    rig.speaker.set_present(false);
    rig.start(1);
    assert_eq!(rig.take_events(), [buffering(1), failed(1, PortError::NoActiveDevice)]);
    rig.speaker.set_present(true);
    rig.start(1);
    assert!(peak(&rig.play_ms(100)) > 0.4);
}

#[test]
fn a_device_that_keeps_dying_is_given_up() {
    let mut rig = Rig::new();
    rig.streams.add_samples("track1", vec![0.5; 2 * SECOND]);
    rig.start(1);
    rig.take_events();
    for _ in 0..4 {
        rig.speaker.switch_device(MIX_RATE);
        rig.settle();
    }
    assert_eq!(rig.speaker.opened(), 4);
    assert_eq!(rig.milestones().last(), Some(&failed(1, PortError::NoActiveDevice)));
    assert!(!rig.jobs.run_one(), "nothing goes on in the background");
}

/// Checks that events tell a consistent story: positions only come from the track that was last
/// announced, and nothing is heard of a track that cannot be opened.
fn follow(audible: &mut Option<EntryId>, event: &EngineEvent) -> Result<(), TestCaseError> {
    match event {
        EngineEvent::Started { entry, .. } => {
            prop_assert_ne!(*entry, UNPLAYABLE);
            *audible = Some(*entry);
        }
        EngineEvent::Position { entry, .. } | EngineEvent::NextNeeded { entry } => {
            prop_assert_eq!(*audible, Some(*entry));
        }
        EngineEvent::Buffering { .. } | EngineEvent::Paused { .. } => *audible = None,
        EngineEvent::Finished { entry } => {
            prop_assert_ne!(*entry, UNPLAYABLE);
            *audible = None;
        }
        EngineEvent::Failed { entry, .. } | EngineEvent::NextFailed { entry, .. } => {
            prop_assert_eq!(*entry, UNPLAYABLE);
        }
    }
    Ok(())
}

const UNPLAYABLE: EntryId = EntryId(4);

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Whatever the user does and however late the network is.
    #[test]
    fn any_sequence_of_commands_is_survived(
        commands in proptest::collection::vec((0_u8..9, 1_u64..=4, 0_usize..40), 1..40),
    ) {
        let mut rig = Rig::at_rate(48_000);
        for id in 1..=3 {
            rig.streams.add_samples(&track_id(id), sine(100.0 * id as f32, 0.5, SECOND / 2));
        }
        let mut audible = None;
        for (command, id, callbacks) in commands {
            rig.send(match command {
                0 => Some(load(id)),
                1 => Some(prepare(id)),
                2 => Some(Message::Prepare(None)),
                3 => Some(Message::Play),
                4 => Some(Message::Pause),
                5 => Some(Message::Seek(ms(id * 150))),
                6 => Some(Message::Stop),
                _ => None,
            });
            if command != 8 {
                rig.settle();
            }
            for _ in 0..callbacks {
                prop_assert!(peak(&rig.speaker.pull(480)) <= 0.51);
                rig.core.step();
            }
            for event in rig.take_events() {
                follow(&mut audible, &event)?;
            }
        }
        // It still works afterwards.
        rig.start(1);
        prop_assert!(peak(&rig.play_ms(100)) > 0.4);
    }
}

// --- With real threads ---------------------------------------------------------------------

/// Generous: only reached when the test fails.
const PATIENCE: Duration = Duration::from_secs(30);

struct Live {
    engine: Engine,
    speaker: MemoryOutput,
    streams: Arc<FakeStreams>,
    events: Receiver<EngineEvent>,
}

impl Live {
    fn new() -> Self {
        let speaker = MemoryOutput::new(48_000);
        let streams = Arc::new(FakeStreams::default());
        let (sender, events) = unbounded();
        let sink: EngineEventSink = Arc::new(move |event| {
            let _ = sender.send(event);
        });
        let device = Box::new(speaker.clone());
        let engine = Engine::start(Arc::clone(&streams) as _, device, sink).unwrap();
        Self { engine, speaker, streams, events }
    }

    fn load(&self, id: u64) {
        self.engine.load(EntryId(id), track_id(id).as_str().into(), Duration::ZERO, true);
    }

    /// Lets the device play until the engine reports `wanted`.
    fn play_until(&self, wanted: impl Fn(&EngineEvent) -> bool) -> EngineEvent {
        assert!(self.speaker.wait_until_running(true, PATIENCE));
        for _ in 0..1_000_000 {
            self.speaker.pull(480);
            thread::yield_now();
            if let Some(event) = self.events.try_iter().find(&wanted) {
                return event;
            }
        }
        panic!("the expected event never came");
    }
}

#[test]
fn threads_play_a_queue_to_its_end() {
    let live = Live::new();
    live.streams.add_samples("track1", sine(440.0, 0.5, SECOND));
    live.streams.add_samples("track2", sine(440.0, 0.5, SECOND));
    live.load(1);
    assert_eq!(live.events.recv_timeout(PATIENCE).unwrap(), buffering(1));
    live.play_until(|event| *event == next_needed(1));
    live.engine.prepare(Some((EntryId(2), "track2".into())));
    live.play_until(|event| matches!(event, EngineEvent::Started { entry: EntryId(2), .. }));
    live.play_until(|event| *event == finished(2));
}

#[test]
fn commands_are_obeyed_while_the_network_is_stuck() {
    let live = Live::new();
    let (unblock, blocked) = unbounded::<()>();
    live.streams.add("track1", move || {
        // Stuck until the test ends.
        let _ = blocked.recv();
        Err(PortError::Offline)
    });
    live.streams.add_samples("track2", sine(440.0, 0.5, SECOND));
    live.load(1);
    assert_eq!(live.events.recv_timeout(PATIENCE).unwrap(), buffering(1));
    live.engine.pause();
    let paused = EngineEvent::Paused { position: Duration::ZERO };
    assert_eq!(live.events.recv_timeout(PATIENCE).unwrap(), paused);
    live.load(2);
    live.play_until(|event| matches!(event, EngineEvent::Started { entry: EntryId(2), .. }));
    drop(unblock);
}

#[test]
fn pausing_lets_the_device_sleep() {
    let live = Live::new();
    live.streams.add_samples("track1", sine(440.0, 0.5, 20 * SECOND));
    live.load(1);
    live.play_until(|event| matches!(event, EngineEvent::Position { .. }));
    live.engine.pause();
    live.play_until(|event| matches!(event, EngineEvent::Paused { .. }));
    live.speaker.pull(4_800);
    assert!(live.speaker.wait_until_running(false, PATIENCE));
    live.engine.play();
    assert!(live.speaker.wait_until_running(true, PATIENCE));
}

#[test]
fn dropping_the_engine_ends_its_thread() {
    let live = Live::new();
    live.streams.add_samples("track1", sine(440.0, 0.5, SECOND));
    live.load(1);
    live.play_until(|event| matches!(event, EngineEvent::Started { .. }));
    let Live { engine, events, .. } = live;
    drop(engine);
    // The sink lives on the engine thread: without it, there is nothing more to receive.
    while let Ok(_event) = events.recv_timeout(PATIENCE) {}
    assert_eq!(events.try_recv(), Err(TryRecvError::Disconnected));
}
