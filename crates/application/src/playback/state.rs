use std::{sync::Arc, time::Duration};

use sillon_domain::{DeviceId, PlayContext, RepeatMode, Track};

use super::{
    PlaybackMode, SleepTimer,
    choice::{Active, Choice},
    core::Cx,
    in_app::{InAppPlayback, Refused},
    journal::{Journal, Saved},
    publisher::Publisher,
    radio::{Attempt, ContextId, Radio, Wish},
    remote::RemotePlayback,
    sleep::Sleep,
    strategy::{Place, QueueEdit, Selection, Session, Strategy, unavailable},
};
use crate::{
    Notice, PlaybackSnapshot, PlaybackStatus,
    ports::{EngineEvent, MediaCommand, PortError, PortResult},
};

/// "Previous" restarts the track once this much of it was played.
const RESTART_AFTER: Duration = Duration::from_secs(3);

/// Remote playback cannot be told to stop at the end of a track: it is paused this long before.
/// Not less than the interval between two ticks.
const REMOTE_END_MARGIN: Duration = Duration::from_secs(1);

/// Everything the player knows, and the rules common to both strategies.
#[derive(Debug)]
pub(super) struct State {
    pub choice: Choice,
    active: Active,
    in_app: InAppPlayback,
    pub remote: RemotePlayback,
    pub radio: Radio,
    sleep: Option<Sleep>,
    /// Another app took the audio output for a moment, and playback was paused for that only.
    interrupted: bool,
    pub publisher: Publisher,
    pub journal: Journal,
}

impl State {
    pub fn new() -> Self {
        let mut state = Self {
            choice: Choice::default(),
            active: Active::Remote,
            in_app: InAppPlayback::default(),
            remote: RemotePlayback::default(),
            radio: Radio::default(),
            sleep: None,
            interrupted: false,
            publisher: Publisher::new(PlaybackSnapshot::default()),
            journal: Journal::default(),
        };
        state.publisher = Publisher::new(state.snapshot());
        state
    }

    // --- Reading ---------------------------------------------------------------------------

    pub const fn sleep(&self) -> Option<Sleep> {
        self.sleep
    }

    pub fn is_fetching_more(&self) -> bool {
        self.radio.is_fetching(self.in_app.context_id())
    }

    fn strategy(&self) -> &dyn Strategy {
        match self.active {
            Active::InApp => &self.in_app,
            Active::Remote => &self.remote,
        }
    }

    fn strategy_mut(&mut self) -> &mut dyn Strategy {
        match self.active {
            Active::InApp => &mut self.in_app,
            Active::Remote => &mut self.remote,
        }
    }

    fn is_playing(&self) -> bool {
        matches!(
            self.strategy().playhead().status,
            PlaybackStatus::Playing | PlaybackStatus::Buffering
        )
    }

    fn snapshot(&self) -> PlaybackSnapshot {
        let strategy = self.strategy();
        let queue = strategy.queue();
        let playhead = strategy.playhead();
        let upcoming = strategy.upcoming();
        let duration = queue.current().map_or(Duration::ZERO, |entry| entry.track.duration);
        let position = playhead.position.min(duration);
        PlaybackSnapshot {
            status: playhead.status,
            output: strategy.output(),
            current: queue.current().cloned(),
            context: queue.context().cloned(),
            position,
            as_of: playhead.as_of,
            shuffled: queue.is_shuffled(),
            repeat: queue.repeat(),
            volume: strategy.volume(),
            upcoming: upcoming.entries,
            manual_len: upcoming.manual_len,
            capabilities: strategy.capabilities(),
            sleep_at: self.sleep.map(|sleep| match sleep {
                Sleep::At(end) => end,
                Sleep::EndOfTrack => playhead.as_of + duration.saturating_sub(position),
            }),
        }
    }

    // --- Commands --------------------------------------------------------------------------

    pub fn play(&mut self, selection: Selection, cx: &mut Cx<'_>) {
        self.interrupted = false;
        self.radio.new_wish();
        self.strategy_mut().play(selection, cx);
    }

    pub fn resume(&mut self, cx: &mut Cx<'_>) {
        self.interrupted = false;
        self.strategy_mut().resume(cx);
    }

    pub fn pause(&mut self, cx: &mut Cx<'_>) {
        self.interrupted = false;
        self.strategy_mut().pause(cx);
    }

    pub fn toggle(&mut self, cx: &mut Cx<'_>) {
        if self.is_playing() { self.pause(cx) } else { self.resume(cx) }
    }

    pub fn next(&mut self, cx: &mut Cx<'_>) {
        self.interrupted = false;
        self.strategy_mut().next(cx);
    }

    pub fn previous(&mut self, cx: &mut Cx<'_>) {
        if self.strategy().playhead().position_at(cx.now) > RESTART_AFTER {
            self.strategy_mut().seek(Duration::ZERO, cx);
        } else {
            self.interrupted = false;
            self.strategy_mut().go_back(cx);
        }
    }

    pub fn seek(&mut self, position: Duration, cx: &mut Cx<'_>) {
        let strategy = self.strategy_mut();
        if let Some(end) = strategy.queue().current().map(|entry| entry.track.duration) {
            strategy.seek(position.min(end), cx);
        }
    }

    pub fn set_shuffled(&mut self, on: bool, seed: u64, cx: &mut Cx<'_>) {
        self.strategy_mut().set_shuffled(on, seed, cx);
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode, cx: &mut Cx<'_>) {
        self.strategy_mut().set_repeat(repeat, cx);
    }

    pub fn cycle_repeat(&mut self, cx: &mut Cx<'_>) {
        let repeat = self.strategy().queue().repeat().cycled();
        self.set_repeat(repeat, cx);
    }

    pub fn set_volume(&mut self, percent: u8, cx: &mut Cx<'_>) {
        self.strategy_mut().set_volume(percent.min(100), cx);
    }

    pub fn enqueue(&mut self, tracks: Vec<Track>, place: Place, cx: &mut Cx<'_>) {
        let first = tracks.first().map(unavailable);
        let tracks: Vec<_> =
            tracks.into_iter().filter(|track| track.playable).map(Arc::new).collect();
        if tracks.is_empty() {
            if let Some(notice) = first {
                cx.notify(notice);
            }
            return;
        }
        let count = tracks.len();
        self.strategy_mut().enqueue(tracks, place, cx);
        cx.notify(Notice::AddedToQueue { count });
    }

    pub fn edit(&mut self, edit: QueueEdit, cx: &mut Cx<'_>) {
        if matches!(edit, QueueEdit::JumpTo(_)) {
            self.interrupted = false;
        }
        self.strategy_mut().edit(edit, cx);
    }

    pub fn set_sleep_timer(&mut self, timer: Option<SleepTimer>, now: Duration) {
        self.sleep = timer.map(|timer| Sleep::start(timer, now));
    }

    /// Orders from the system. The rules about losing the audio output only concern sound made
    /// on this phone.
    pub fn handle(&mut self, command: MediaCommand, cx: &mut Cx<'_>) {
        let in_app = self.active == Active::InApp;
        match command {
            MediaCommand::Play => self.resume(cx),
            MediaCommand::Pause => self.pause(cx),
            MediaCommand::TogglePlay => self.toggle(cx),
            MediaCommand::Next => self.next(cx),
            MediaCommand::Previous => self.previous(cx),
            MediaCommand::SeekTo(position) => self.seek(position, cx),
            MediaCommand::Stop => {
                self.pause(cx);
                self.publisher.dismiss();
            }
            MediaCommand::FocusLostTransient if in_app && self.is_playing() => {
                self.pause(cx);
                self.interrupted = true;
            }
            MediaCommand::FocusGained if self.interrupted => self.resume(cx),
            MediaCommand::FocusLost | MediaCommand::BecomingNoisy if in_app => self.pause(cx),
            MediaCommand::FocusLostTransient
            | MediaCommand::FocusGained
            | MediaCommand::FocusLost
            | MediaCommand::BecomingNoisy
            // Belongs to the library: the controller does it.
            | MediaCommand::ToggleLike => {}
        }
    }

    // --- Radio -----------------------------------------------------------------------------

    pub fn start_radio(&mut self, seed: Track, shuffle_seed: u64, cx: &mut Cx<'_>) {
        let wish = self.radio.new_wish();
        cx.job(move |core| {
            let answer = core.ports.radio.similar_tracks(&seed.uri());
            core.update(|state, cx| state.on_radio(wish, seed, answer, shuffle_seed, cx));
        });
    }

    fn on_radio(
        &mut self,
        wish: Wish,
        seed: Track,
        answer: PortResult<Vec<Track>>,
        shuffle_seed: u64,
        cx: &mut Cx<'_>,
    ) {
        if !self.radio.is_current(wish) {
            return;
        }
        let similar = match answer {
            Ok(similar) if similar.is_empty() => Err(PortError::NotFound),
            answer => answer,
        };
        match similar {
            Ok(similar) => {
                let context = PlayContext::Radio(seed.id.clone());
                let tracks = std::iter::once(seed).chain(similar).map(Arc::new).collect();
                let selection = Selection {
                    context,
                    tracks,
                    start: Some(0),
                    shuffled: None,
                    seed: shuffle_seed,
                };
                self.play(selection, cx);
            }
            Err(error) => cx.notify(Notice::ActionFailed(error)),
        }
    }

    /// Autoplay: goes on with similar tracks when the context is on its last track.
    fn fetch_more(&mut self, cx: &mut Cx<'_>) {
        let queue = self.in_app.queue();
        let Some(entry) = queue.current() else { return };
        let wanted = self.active == Active::InApp
            && self.in_app.playhead().status == PlaybackStatus::Playing
            && queue.repeat() == RepeatMode::Off
            && queue.is_context_over();
        if wanted {
            let attempt = Attempt { entry: entry.id, end_is_near: self.in_app.is_next_needed() };
            self.radio.fetch(self.in_app.context_id(), entry.track.uri(), attempt, cx);
        }
    }

    pub fn on_more_tracks(
        &mut self,
        context: ContextId,
        answer: PortResult<Vec<Track>>,
        cx: &mut Cx<'_>,
    ) {
        // Otherwise the context was left, or another strategy took over.
        if self.is_fetching_more() && context == self.in_app.context_id() {
            let queue = self.in_app.queue();
            let mut tracks = self.radio.select(answer, queue);
            if !self.radio.autoplay || queue.repeat() != RepeatMode::Off {
                tracks.clear();
            }
            self.in_app.extend(tracks, cx);
        }
    }

    // --- Choice of the strategy ------------------------------------------------------------

    pub fn set_mode(&mut self, mode: PlaybackMode, cx: &mut Cx<'_>) {
        self.choice.mode = Some(mode);
        self.choice.on_device = false;
        self.reselect(cx);
    }

    pub fn set_in_app_enabled(&mut self, enabled: bool, cx: &mut Cx<'_>) {
        self.choice.in_app_enabled = enabled;
        self.reselect(cx);
    }

    pub fn transfer(&mut self, device: DeviceId, cx: &mut Cx<'_>) {
        self.interrupted = false;
        self.choice.on_device = true;
        if self.active == Active::Remote {
            self.remote.transfer(device);
            return;
        }
        self.active = Active::Remote;
        let session = self.in_app.hand_over(cx);
        let playing = session.playing;
        self.remote.take_over(Session { playing: false, ..session }, cx);
        self.remote.transfer(device);
        if playing {
            self.remote.resume(cx);
        }
    }

    pub fn transfer_here(&mut self, cx: &mut Cx<'_>) {
        self.choice.on_device = false;
        self.reselect(cx);
        if self.active == Active::Remote {
            let refused = self.choice.in_app_enabled && self.choice.refused;
            let error =
                if refused { PortError::NativePlaybackRefused } else { PortError::Unsupported };
            cx.notify(Notice::ActionFailed(error));
        }
    }

    fn reselect(&mut self, cx: &mut Cx<'_>) {
        let wanted = self.choice.wanted();
        if wanted != self.active {
            self.interrupted = false;
            let session = self.strategy_mut().hand_over(cx);
            self.active = wanted;
            self.strategy_mut().take_over(session, cx);
        }
    }

    pub fn on_engine_event(&mut self, event: EngineEvent, cx: &mut Cx<'_>) {
        if self.in_app.on_event(event, cx) != Refused(true) {
            return;
        }
        self.choice.refused = true;
        if self.choice.mode() == PlaybackMode::Automatic {
            cx.notify(Notice::SwitchedToRemote);
            self.reselect(cx);
        } else {
            self.in_app.halt(cx);
            cx.notify(Notice::ActionFailed(PortError::NativePlaybackRefused));
        }
    }

    // --- Life cycle ------------------------------------------------------------------------

    /// Continues the last run, paused, unless the user was faster.
    pub fn restore(&mut self, saved: Saved, cx: &mut Cx<'_>) {
        self.choice.mode = self.choice.mode.or(saved.mode);
        self.reselect(cx);
        let queue = self.strategy().queue();
        let untouched = queue.current().is_none() && queue.manual_len() == 0;
        if let (true, Some(queue)) = (untouched, saved.queue) {
            let session = Session { queue, position: saved.position, playing: false };
            self.strategy_mut().take_over(session, cx);
        }
    }

    /// Forgets everything about what was playing.
    pub fn reset(&mut self, cx: &mut Cx<'_>) {
        let old = self.strategy_mut().hand_over(cx);
        // Both were about the account or the wishes of whoever leaves.
        self.choice.refused = false;
        self.choice.on_device = false;
        self.active = self.choice.wanted();
        let mut session = Session::default();
        session.queue.supersede(&old.queue);
        self.strategy_mut().take_over(session, cx);
        self.radio.new_wish();
        self.sleep = None;
        self.interrupted = false;
    }

    /// Nobody will play here anymore. Returns whether a device still has to be told to stop, which
    /// is then up to the caller.
    pub fn leave(&mut self, cx: &mut Cx<'_>) -> bool {
        self.choice.in_app_enabled = false;
        self.reset(cx);
        self.remote.take_farewell()
    }

    pub fn tick(&mut self, cx: &mut Cx<'_>) {
        if self.active == Active::Remote {
            self.remote.tick(cx);
        }
    }

    /// Draws the consequences of a change, whatever it was.
    pub fn settle(&mut self, cx: &mut Cx<'_>) {
        if let Some(track) = self.strategy().queue().current_track().cloned() {
            self.radio.remember(&track);
        }
        self.check_sleep_timer(cx);
        self.fetch_more(cx);
        cx.sleep = self.sleep;
        self.in_app.settle(cx);
        self.remote.settle(cx);
        self.publisher.publish(self.snapshot(), self.interrupted, cx);
        let strategy = match self.active {
            Active::InApp => &self.in_app as &dyn Strategy,
            Active::Remote => &self.remote,
        };
        self.journal.update(self.choice.mode(), strategy.queue(), strategy.playhead(), cx);
    }

    fn check_sleep_timer(&mut self, cx: &mut Cx<'_>) {
        let over = match self.sleep {
            None => false,
            Some(Sleep::At(end)) => cx.now >= end,
            Some(Sleep::EndOfTrack) => cx.track_ended || self.is_remote_track_ending(cx.now),
        };
        if over {
            self.sleep = None;
            self.pause(cx);
        }
    }

    fn is_remote_track_ending(&self, now: Duration) -> bool {
        let playhead = self.remote.playhead();
        let end = self.remote.queue().current().map(|entry| entry.track.duration);
        self.active == Active::Remote
            && playhead.status == PlaybackStatus::Playing
            && end.is_some_and(|end| playhead.position_at(now) + REMOTE_END_MARGIN >= end)
    }
}
