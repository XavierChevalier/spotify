use std::{sync::Arc, time::Duration};

use sillon_domain::{EntryId, PlayQueue, RepeatMode, SkipReason, Track};

use super::{
    core::Cx,
    queue::TrackedQueue,
    radio::ContextId,
    sleep::Sleep,
    strategy::{Place, Playhead, QueueEdit, Selection, Session, Strategy, Upcoming, unavailable},
};
use crate::{
    Capabilities, Notice, Output, PlaybackStatus,
    ports::{EngineEvent, PortError},
};

/// Tracks in a row that may fail before concluding that the problem is elsewhere.
const MAX_FAILURES: u8 = 3;

/// For how long after a seek the engine may still report where it was before.
const SEEK_ECHO: Duration = Duration::from_secs(1);

/// How far from the target of a seek a position belongs to the time before it.
const SEEK_TOLERANCE: Duration = Duration::from_millis(1_500);

/// Plays the queue on this phone, through the audio engine.
#[derive(Debug)]
pub(super) struct InAppPlayback {
    queue: TrackedQueue,
    context: ContextId,
    /// What the user wants, as opposed to what the engine manages to do.
    wants_play: bool,
    deck: Deck,
    position: Duration,
    as_of: Duration,
    /// Target and time of the last seek, until the engine confirms it.
    seek: Option<(Duration, Duration)>,
    failures: u8,
    volume: u8,
    /// Last gain given to the engine.
    gain: Option<f32>,
}

/// What the engine holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Deck {
    #[default]
    Empty,
    /// The queue ended while more tracks were being fetched: play them when they arrive.
    AwaitingMore,
    /// The current entry.
    Loaded { audible: bool, follow_up: FollowUp },
}

/// What the engine was told to play after the current entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FollowUp {
    /// The engine asked for it, and from then on has to know about every change.
    asked: bool,
    declared: Option<EntryId>,
    /// Everything declared since the current entry was loaded. The engine may have started any of
    /// them just before hearing about a change.
    offered: Vec<EntryId>,
}

impl Default for InAppPlayback {
    fn default() -> Self {
        Self {
            queue: TrackedQueue::default(),
            context: ContextId::default(),
            wants_play: false,
            deck: Deck::Empty,
            position: Duration::ZERO,
            as_of: Duration::ZERO,
            seek: None,
            failures: 0,
            volume: 100,
            gain: None,
        }
    }
}

/// How to react to a track that cannot be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// This track only: try another one.
    Skip,
    /// Any track would fail the same way.
    Stop,
}

impl Verdict {
    const fn of(error: &PortError) -> Self {
        match error {
            PortError::Offline
            // No audio output.
            | PortError::NoActiveDevice
            | PortError::RateLimited { .. }
            | PortError::Unauthorized
            | PortError::PremiumRequired
            | PortError::NativePlaybackRefused => Self::Stop,
            _ => Self::Skip,
        }
    }
}

/// The account cannot play in-app at all: somebody else has to decide what to do.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub(super) struct Refused(pub bool);

impl InAppPlayback {
    /// Reacts to the engine. Events about anything but what is loaded are ignored: they were sent
    /// before the engine heard of the last command.
    pub fn on_event(&mut self, event: EngineEvent, cx: &mut Cx<'_>) -> Refused {
        match event {
            EngineEvent::Started { entry, position } => self.on_started(entry, position, cx),
            EngineEvent::Position { entry, position } if self.is_loaded(entry) => {
                self.on_position(position, cx.now);
            }
            EngineEvent::Buffering { entry } if self.is_loaded(entry) => {
                self.place(self.playhead().position_at(cx.now), cx.now);
                self.set_audible(false);
            }
            EngineEvent::Paused { position } => self.on_paused(position, cx.now),
            EngineEvent::NextNeeded { entry } if self.is_loaded(entry) => {
                let next = self.wanted_next(cx.sleep);
                self.declare_next(next, cx);
            }
            EngineEvent::Finished { entry } if self.is_loaded(entry) => self.on_finished(cx),
            EngineEvent::Failed { entry, error } if self.is_loaded(entry) => {
                return self.on_failed(error, cx);
            }
            EngineEvent::NextFailed { entry, error } => self.on_next_failed(entry, &error, cx),
            EngineEvent::Position { .. }
            | EngineEvent::Buffering { .. }
            | EngineEvent::NextNeeded { .. }
            | EngineEvent::Finished { .. }
            | EngineEvent::Failed { .. } => {}
        }
        Refused(false)
    }

    /// Keeps the engine in line with the queue, the volume and the sleep timer.
    pub fn settle(&mut self, cx: &mut Cx<'_>) {
        // A change of volume while silent waits for the next sound: raising it during the pause
        // that ends a fade would be heard.
        if self.wants_play {
            let fade = cx.sleep.map_or(1.0, |sleep| sleep.gain(cx.now));
            let gain = f32::from(self.volume) / 100.0 * fade;
            if self.gain.is_none_or(|sent| (sent - gain).abs() > f32::EPSILON) {
                self.gain = Some(gain);
                cx.engine(move |engine| engine.set_volume(gain));
            }
        }
        let next = self.wanted_next(cx.sleep);
        if let Deck::Loaded { follow_up, .. } = &self.deck
            && follow_up.asked
            && follow_up.declared != next
        {
            self.declare_next(next, cx);
        }
    }

    pub const fn context_id(&self) -> ContextId {
        self.context
    }

    /// The engine asked what follows the current track.
    pub const fn is_next_needed(&self) -> bool {
        matches!(&self.deck, Deck::Loaded { follow_up, .. } if follow_up.asked)
    }

    /// Adds tracks at the end, and plays them at once if they were waited for. An empty list
    /// means that there is nothing more.
    pub fn extend(&mut self, tracks: Vec<Arc<Track>>, cx: &mut Cx<'_>) {
        cx.more_coming = false;
        if !tracks.is_empty() {
            self.queue.edit().extend(tracks);
        }
        if self.deck == Deck::AwaitingMore {
            self.move_on(SkipReason::TrackEnded, cx);
        }
    }

    /// Stops where it is. Playing again loads the track again.
    pub fn halt(&mut self, cx: &mut Cx<'_>) {
        self.place(self.playhead().position_at(cx.now), cx.now);
        self.wants_play = false;
        self.unload(cx);
    }

    // --- Events ----------------------------------------------------------------------------

    fn on_started(&mut self, entry: EntryId, position: Duration, cx: &mut Cx<'_>) {
        let Deck::Loaded { follow_up, .. } = &mut self.deck else { return };
        if self.queue.current().is_some_and(|current| current.id == entry) {
            if follow_up.declared == Some(entry) {
                // The track repeats: the declaration was used up.
                follow_up.declared = None;
            }
        } else if follow_up.offered.contains(&entry) {
            *follow_up = FollowUp::default();
            cx.track_ended = true;
            let expected = self.queue.peek_next().is_some_and(|next| next.id == entry);
            let moved = self.queue.travel(|queue| {
                if expected { queue.advance(SkipReason::TrackEnded) } else { queue.jump_to(entry) }
            });
            if !moved {
                // Removed from the queue while the engine was starting it.
                self.move_on(SkipReason::TrackEnded, cx);
                return;
            }
        } else {
            return;
        }
        self.failures = 0;
        self.seek = None;
        self.set_audible(true);
        self.place(position, cx.now);
    }

    fn on_position(&mut self, position: Duration, now: Duration) {
        if self.is_echo(position, now) {
            return;
        }
        self.seek = None;
        self.set_audible(true);
        self.place(position, now);
    }

    /// The engine only pauses when told to: if the user wants music, this is about a pause before
    /// that.
    fn on_paused(&mut self, position: Duration, now: Duration) {
        let is_loaded = matches!(self.deck, Deck::Loaded { .. });
        if is_loaded && !self.wants_play && !self.is_echo(position, now) {
            self.place(position, now);
        }
    }

    fn on_finished(&mut self, cx: &mut Cx<'_>) {
        self.deck = Deck::Empty;
        cx.track_ended = true;
        if cx.sleep == Some(Sleep::EndOfTrack) {
            self.wants_play = false;
        }
        self.move_on(SkipReason::TrackEnded, cx);
    }

    fn on_failed(&mut self, error: PortError, cx: &mut Cx<'_>) -> Refused {
        if error == PortError::NativePlaybackRefused {
            return Refused(true);
        }
        if Verdict::of(&error) == Verdict::Stop {
            self.halt(cx);
            cx.notify(Notice::ActionFailed(error));
            return Refused(false);
        }
        self.failures += 1;
        if let Some(entry) = self.queue.current() {
            cx.notify(unavailable(&entry.track));
        }
        if self.failures >= MAX_FAILURES {
            self.halt(cx);
        } else {
            // Not `TrackEnded`: a track on repeat would fail for ever.
            self.move_on(SkipReason::UserRequest, cx);
        }
        Refused(false)
    }

    /// The engine could not get ready for what follows; the current track is still playing.
    fn on_next_failed(&mut self, entry: EntryId, error: &PortError, cx: &mut Cx<'_>) {
        let Deck::Loaded { follow_up, .. } = &mut self.deck else { return };
        if follow_up.declared != Some(entry) {
            return;
        }
        follow_up.declared = None;
        let track = self.queue.upcoming().find(|next| next.id == entry).map(|next| &next.track);
        if let (Verdict::Skip, Some(track)) = (Verdict::of(error), track.cloned())
            && self.failures + 1 < MAX_FAILURES
        {
            // The entry that takes its place is declared by `settle`.
            self.failures += 1;
            self.queue.edit().remove(entry);
            cx.notify(unavailable(&track));
        } else {
            // Not this track's fault, or too many failures: see again when its turn comes.
            follow_up.asked = false;
            cx.engine(|engine| engine.prepare(None));
        }
    }

    // --- Moving ----------------------------------------------------------------------------

    fn move_on(&mut self, reason: SkipReason, cx: &mut Cx<'_>) {
        if self.queue.travel(|queue| queue.advance(reason)) {
            self.enter_current(cx);
        } else if cx.more_coming && self.wants_play {
            self.unload(cx);
            self.place(Duration::ZERO, cx.now);
            self.deck = Deck::AwaitingMore;
        } else {
            self.wants_play = false;
            self.enter_current(cx);
        }
    }

    /// Goes to the start of the current entry, which just changed.
    fn enter_current(&mut self, cx: &mut Cx<'_>) {
        if self.wants_play {
            self.load(Duration::ZERO, cx);
        } else {
            self.unload(cx);
            self.place(Duration::ZERO, cx.now);
        }
    }

    fn load(&mut self, position: Duration, cx: &mut Cx<'_>) {
        let Some(entry) = self.queue.current() else { return };
        let (id, track) = (entry.id, entry.track.id.clone());
        cx.engine(move |engine| engine.load(id, track, position, true));
        self.wants_play = true;
        self.deck = Deck::Loaded { audible: false, follow_up: FollowUp::default() };
        self.seek = None;
        self.place(position, cx.now);
    }

    fn unload(&mut self, cx: &mut Cx<'_>) {
        if matches!(self.deck, Deck::Loaded { .. }) {
            cx.engine(|engine| engine.stop());
        }
        self.deck = Deck::Empty;
    }

    /// The user asks for the current entry, whatever happened before.
    fn start_current(&mut self, cx: &mut Cx<'_>) {
        self.failures = 0;
        self.load(Duration::ZERO, cx);
    }

    // --- What follows ----------------------------------------------------------------------

    fn wanted_next(&self, sleep: Option<Sleep>) -> Option<EntryId> {
        if sleep == Some(Sleep::EndOfTrack) {
            return None;
        }
        self.queue.peek_next().map(|entry| entry.id)
    }

    fn declare_next(&mut self, next: Option<EntryId>, cx: &mut Cx<'_>) {
        let Deck::Loaded { follow_up, .. } = &mut self.deck else { return };
        follow_up.asked = true;
        follow_up.declared = next;
        follow_up.offered.extend(next);
        let next = self.queue.peek_next().filter(|entry| Some(entry.id) == next);
        let next = next.map(|entry| (entry.id, entry.track.id.clone()));
        cx.engine(move |engine| engine.prepare(next));
    }

    // --- Small things ----------------------------------------------------------------------

    fn is_loaded(&self, entry: EntryId) -> bool {
        matches!(self.deck, Deck::Loaded { .. })
            && self.queue.current().is_some_and(|current| current.id == entry)
    }

    /// Whether `position` was measured before the engine heard of the last seek.
    fn is_echo(&self, position: Duration, now: Duration) -> bool {
        self.seek.is_some_and(|(target, at)| {
            now.saturating_sub(at) < SEEK_ECHO && position.abs_diff(target) > SEEK_TOLERANCE
        })
    }

    const fn place(&mut self, position: Duration, now: Duration) {
        self.position = position;
        self.as_of = now;
    }

    const fn set_audible(&mut self, now: bool) {
        if let Deck::Loaded { audible, .. } = &mut self.deck {
            *audible = now;
        }
    }
}

impl Strategy for InAppPlayback {
    fn play(&mut self, selection: Selection, cx: &mut Cx<'_>) {
        let Selection { context, tracks, start, shuffled, seed } = selection;
        if !tracks.iter().any(|track| track.playable) {
            cx.notify(Notice::ActionFailed(PortError::NotFound));
            return;
        }
        let queue = self.queue.edit();
        if let Some(shuffled) = shuffled {
            queue.set_shuffled(shuffled, seed);
        }
        queue.play(context, tracks, start, seed);
        self.context.0 += 1;
        self.start_current(cx);
    }

    fn resume(&mut self, cx: &mut Cx<'_>) {
        if self.wants_play {
            return;
        }
        self.failures = 0;
        if self.queue.current().is_none() {
            // Tracks added by hand to an empty queue.
            if self.queue.travel(|queue| queue.advance(SkipReason::UserRequest)) {
                self.start_current(cx);
            }
        } else if matches!(self.deck, Deck::Loaded { .. }) {
            self.wants_play = true;
            self.place(self.position, cx.now);
            cx.engine(|engine| engine.play());
        } else {
            self.load(self.position, cx);
        }
    }

    fn pause(&mut self, cx: &mut Cx<'_>) {
        if !self.wants_play {
            return;
        }
        self.place(self.playhead().position_at(cx.now), cx.now);
        self.wants_play = false;
        if matches!(self.deck, Deck::Loaded { .. }) {
            cx.engine(|engine| engine.pause());
        } else {
            self.deck = Deck::Empty;
        }
    }

    fn next(&mut self, cx: &mut Cx<'_>) {
        self.failures = 0;
        self.wants_play = true;
        self.move_on(SkipReason::UserRequest, cx);
    }

    fn go_back(&mut self, cx: &mut Cx<'_>) {
        let before = self.queue.current().map(|entry| entry.id);
        if !self.queue.travel(PlayQueue::go_back) {
            return;
        }
        if before.is_some_and(|entry| self.is_loaded(entry)) {
            self.seek(Duration::ZERO, cx);
            self.resume(cx);
        } else {
            self.start_current(cx);
        }
    }

    fn seek(&mut self, position: Duration, cx: &mut Cx<'_>) {
        self.place(position, cx.now);
        if matches!(self.deck, Deck::Loaded { .. }) {
            self.seek = Some((position, cx.now));
            cx.engine(move |engine| engine.seek(position));
        }
    }

    fn set_shuffled(&mut self, on: bool, seed: u64, _: &mut Cx<'_>) {
        self.queue.edit().set_shuffled(on, seed);
    }

    fn set_repeat(&mut self, repeat: RepeatMode, _: &mut Cx<'_>) {
        self.queue.edit().set_repeat(repeat);
    }

    fn set_volume(&mut self, percent: u8, _: &mut Cx<'_>) {
        self.volume = percent;
    }

    fn enqueue(&mut self, tracks: Vec<Arc<Track>>, place: Place, _: &mut Cx<'_>) {
        self.queue.enqueue_all(tracks, place);
    }

    fn edit(&mut self, edit: QueueEdit, cx: &mut Cx<'_>) {
        match edit {
            QueueEdit::Remove(entry) => _ = self.queue.edit().remove(entry),
            QueueEdit::Move { entry, to } => _ = self.queue.edit().move_entry(entry, to),
            QueueEdit::ClearManual => self.queue.edit().clear_manual(),
            QueueEdit::JumpTo(entry) => {
                if self.queue.travel(|queue| queue.jump_to(entry)) {
                    self.start_current(cx);
                }
            }
        }
    }

    fn take_over(&mut self, session: Session, cx: &mut Cx<'_>) {
        self.queue = session.queue;
        self.context.0 += 1;
        self.place(session.position, cx.now);
        if session.playing {
            self.load(session.position, cx);
        }
    }

    fn hand_over(&mut self, cx: &mut Cx<'_>) -> Session {
        let position = self.playhead().position_at(cx.now);
        self.unload(cx);
        let queue = std::mem::take(&mut self.queue);
        let session = Session { queue, position, playing: self.wants_play };
        // What outlives the session.
        let Self { mut context, volume, gain, .. } = *self;
        context.0 += 1;
        *self = Self { context, volume, gain, ..Self::default() };
        session
    }

    fn queue(&self) -> &TrackedQueue {
        &self.queue
    }

    fn playhead(&self) -> Playhead {
        let status = match self.deck {
            _ if self.queue.current().is_none() => PlaybackStatus::Idle,
            _ if !self.wants_play => PlaybackStatus::Paused,
            Deck::Loaded { audible: true, .. } => PlaybackStatus::Playing,
            _ => PlaybackStatus::Buffering,
        };
        Playhead { status, position: self.position, as_of: self.as_of }
    }

    fn upcoming(&self) -> Upcoming {
        Upcoming { entries: self.queue.following(), manual_len: self.queue.manual_len() }
    }

    fn output(&self) -> Output {
        Output::InApp
    }

    fn volume(&self) -> Option<u8> {
        Some(self.volume)
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { edit_queue: true, audio_effects: true }
    }
}
