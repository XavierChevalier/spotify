//! Playback on a device of the account.
//!
//! Commands show their effect at once, then travel one at a time. The device is asked for its
//! state from time to time, and what it says wins over what was believed, except about commands
//! it had not heard of when it answered.

mod belief;
mod command;
mod gist;
mod polls;

use std::{collections::VecDeque, sync::Arc, time::Duration};

use sillon_domain::{
    Device, DeviceId, DeviceKind, MediaUri, PlayContext, RepeatMode, SkipReason, Track, TrackId,
};

use self::{
    belief::{Belief, ForeignIds, Motion},
    command::Command,
    gist::Gist,
    polls::Polls,
};
use super::{
    core::Cx,
    queue::TrackedQueue,
    strategy::{Place, Playhead, QueueEdit, Selection, Session, Strategy, Upcoming},
};
use crate::{
    Capabilities, Notice, Output,
    ports::{PortError, PortResult, RemotePlayer, RemoteState},
};

/// How many answers in a row may describe what was before the last command. The service can take
/// a few seconds to notice what it was told.
const ECHOES: u8 = 2;

/// Less than this before its end, a track that gave way to another had played to its end.
const NEAR_THE_END: Duration = Duration::from_secs(3);

/// How many times to look for a device after launching the official app, once per tick.
const SEARCHES: u8 = 10;

/// Drives a device through the service.
#[derive(Debug, Default)]
pub(super) struct RemotePlayback {
    /// What is shown: `confirmed` plus the commands on their way.
    belief: Belief,
    /// What the device last said or acknowledged. Restored when a command fails.
    confirmed: Belief,
    /// What the device last said, `None` when it was not asked yet.
    heard: Option<Gist>,
    /// How many more answers may be about the time before the last command.
    echoes: u8,
    /// Commands to send, each with what to believe once it is acknowledged.
    pending: VecDeque<(Command, Belief)>,
    /// Playback left a device that was playing: it has to be told to stop, once whatever is on
    /// its way has arrived. Whether it does is no longer our concern.
    farewell: bool,
    /// A command is on its way.
    sending: bool,
    /// Changes with each command: tells an answer given before it.
    revision: u64,
    /// Changes when playback leaves or comes back: what was sent before is no longer our concern.
    epoch: u64,
    search: Option<Search>,
    polls: Polls,
    /// What comes next is as the device said, or as it is expected to say.
    order_known: bool,
    known_devices: Vec<Device>,
    last_device: Option<DeviceId>,
    foreign_ids: ForeignIds,
}

/// No device is active: launch the official app and wait for it to show up. The command that
/// needs a device waits at the front of `pending`.
#[derive(Clone, Copy, Debug)]
struct Search {
    left: u8,
    step: SearchStep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchStep {
    Launching,
    /// Until the next tick.
    Waiting,
    Listing,
    /// A device was found: commands can go.
    Found,
}

/// What a poll brings back. The second part is what comes next, when it was asked for.
type Answer = PortResult<Option<(RemoteState, Option<Vec<Track>>)>>;

impl RemotePlayback {
    /// Continues on another device.
    pub fn transfer(&mut self, device: DeviceId) {
        self.last_device = Some(device.clone());
        if let Some(known) = self.known_devices.iter().find(|known| known.id == device) {
            self.belief.device = Some(Device { active: true, ..known.clone() });
        }
        if self.search.take().is_some() {
            self.go_through(device);
        } else {
            let play = self.belief.live && self.belief.wants_play();
            self.issue(Command::Transfer { device, play });
        }
    }

    pub fn set_known_devices(&mut self, devices: Vec<Device>) {
        self.known_devices = devices;
    }

    pub fn set_foreground(&mut self, visible: bool, now: Duration) {
        self.polls.set_foreground(visible, now);
    }

    pub fn tick(&mut self, cx: &mut Cx<'_>) {
        match &mut self.search {
            Some(search) if search.step == SearchStep::Waiting => {
                search.left = search.left.saturating_sub(1);
                search.step = SearchStep::Listing;
                cx.job(|core| {
                    let devices = core.ports.remote.devices();
                    core.update(|state, cx| state.remote.on_listed(devices, cx));
                });
            }
            Some(_) => {}
            None => self.poll(cx),
        }
    }

    /// Sends the next command, if the previous one arrived.
    pub fn settle(&mut self, cx: &mut Cx<'_>) {
        let searching = self.search.is_some_and(|search| search.step != SearchStep::Found);
        if self.sending {
            return;
        }
        if self.take_farewell() {
            self.sending = true;
            cx.job(|core| {
                Self::say_farewell(&*core.ports.remote);
                core.update(|state, _| state.remote.sending = false);
            });
            return;
        }
        if searching {
            return;
        }
        let Some((command, after)) = self.pending.pop_front() else { return };
        self.sending = true;
        let epoch = self.epoch;
        cx.job(move |core| {
            let result = command.send(&*core.ports.remote);
            core.update(|state, cx| state.remote.on_sent(epoch, command, after, result, cx));
        });
    }

    /// Whether a device has to be told to stop. Asked once: the caller does it.
    pub const fn take_farewell(&mut self) -> bool {
        std::mem::replace(&mut self.farewell, false)
    }

    pub fn say_farewell(remote: &dyn RemotePlayer) {
        if let Err(error) = Command::Pause.send(remote) {
            log::info!("the device left behind was not paused: {error}");
        }
    }

    // --- Commands --------------------------------------------------------------------------

    fn issue(&mut self, command: Command) {
        self.revision += 1;
        self.pending.retain(|(older, _)| !command.replaces(older));
        self.pending.push_back((command, self.belief.clone()));
    }

    /// Makes the device play what is believed to play.
    fn start(&mut self, now: Duration) {
        let Some(request) = self.belief.request() else { return };
        let queue = &self.belief.queue;
        let (shuffled, repeat) = (queue.is_shuffled(), queue.repeat());
        // In a plain list, tracks added by hand are already at their place.
        let listed = queue.context().is_some_and(|context| *context != request.context);
        let by_hand = if listed { 0 } else { queue.manual_len() };
        let by_hand: Vec<_> = queue.upcoming().take(by_hand).map(|e| e.track.uri()).collect();

        let is_new = !std::mem::replace(&mut self.belief.live, true);
        self.belief.place(request.position, now);
        self.belief.motion = Motion::Starting;
        self.order_known = false;
        self.issue(Command::Play(request));
        if is_new {
            self.issue(Command::SetShuffle(shuffled));
            self.issue(Command::SetRepeat(repeat));
            for track in by_hand {
                self.issue(Command::Enqueue(track));
            }
        }
    }

    fn on_sent(
        &mut self,
        epoch: u64,
        command: Command,
        after: Belief,
        result: PortResult<()>,
        cx: &mut Cx<'_>,
    ) {
        self.sending = false;
        if epoch != self.epoch {
            return;
        }
        let Err(error) = result else {
            self.on_acknowledged(&command, after, cx.now);
            return;
        };
        if let PortError::RateLimited { retry_after } = error {
            self.polls.hush(cx.now, retry_after);
        }
        self.polls.ask_now(cx.now);
        if self.search.is_some() && matches!(command, Command::Transfer { .. }) {
            self.search_again(cx);
        } else if error == PortError::NoActiveDevice && command.starts_playback() {
            if self.belief.wants_play() {
                self.pending.push_front((command, after));
                self.search(cx);
            } else {
                self.detach(cx.now);
            }
        } else {
            if command.is_essential() || self.pending.is_empty() {
                self.roll_back();
            }
            cx.notify(match error {
                PortError::NoActiveDevice => Notice::NoRemoteDevice,
                error => Notice::ActionFailed(error),
            });
        }
    }

    fn on_acknowledged(&mut self, command: &Command, after: Belief, now: Duration) {
        if command.starts_playback() {
            self.search = None;
        }
        self.confirmed = after;
        self.confirmed.arrive(now);
        if !self.pending.iter().any(|(next, _)| next.changes_track()) {
            self.belief.arrive(now);
        }
        self.echoes = ECHOES;
        self.polls.ask_after_command(now);
    }

    fn roll_back(&mut self) {
        self.pending.clear();
        self.search = None;
        self.belief = self.confirmed.clone();
    }

    /// No device plays this anymore: the session waits here, paused.
    fn detach(&mut self, now: Duration) {
        self.pending.clear();
        self.search = None;
        self.belief.set_motion(Motion::Paused, now);
        self.belief.live = false;
        self.belief.device = None;
        self.confirmed = self.belief.clone();
    }

    // --- Search for a device ---------------------------------------------------------------

    fn search(&mut self, cx: &mut Cx<'_>) {
        self.belief.set_motion(Motion::Starting, cx.now);
        if self.search.is_some() {
            // Found, but not ready yet.
            self.search_again(cx);
            return;
        }
        self.search = Some(Search { left: SEARCHES, step: SearchStep::Launching });
        cx.job(|core| {
            let launched = core.ports.launcher.launch();
            core.update(|state, _| state.remote.on_launched(&launched));
        });
    }

    fn on_launched(&mut self, launched: &PortResult<()>) {
        let Some(search) = &mut self.search else { return };
        if let Err(error) = launched {
            log::debug!("cannot launch the official app: {error}");
            // A speaker may still be there, but nothing new will show up.
            search.left = 1;
        }
        search.step = SearchStep::Waiting;
    }

    fn on_listed(&mut self, devices: PortResult<Vec<Device>>, cx: &mut Cx<'_>) {
        let Some(search) = &mut self.search else { return };
        if search.step != SearchStep::Listing {
            return;
        }
        self.known_devices = devices.unwrap_or_else(|error| {
            log::debug!("cannot list devices: {error}");
            Vec::new()
        });
        let last = self.last_device.as_ref();
        // The app just launched is on this phone; anything else may be in another room.
        let best = self.known_devices.iter().max_by_key(|device| {
            (Some(&device.id) == last, device.active, device.kind == DeviceKind::Phone)
        });
        match best.map(|device| device.id.clone()) {
            Some(device) => {
                search.step = SearchStep::Found;
                self.go_through(device);
            }
            None => self.search_again(cx),
        }
    }

    fn search_again(&mut self, cx: &mut Cx<'_>) {
        let Some(search) = &mut self.search else { return };
        if search.left > 0 {
            search.step = SearchStep::Waiting;
        } else {
            self.detach(cx.now);
            cx.notify(Notice::NoRemoteDevice);
        }
    }

    /// Activates `device` before anything else.
    fn go_through(&mut self, device: DeviceId) {
        self.revision += 1;
        let transfer = Command::Transfer { device, play: false };
        self.pending.push_front((transfer, self.confirmed.clone()));
    }

    // --- Polling ---------------------------------------------------------------------------

    fn poll(&mut self, cx: &mut Cx<'_>) {
        if self.sending || !self.pending.is_empty() || !self.polls.is_due(cx.now) {
            return;
        }
        self.polls.started();
        let revision = self.revision;
        let track = self.belief.queue.current_track().cloned();
        let known = self.order_known.then(|| (track, self.belief.queue.is_shuffled()));
        cx.job(move |core| {
            let answer = ask(&*core.ports.remote, known.as_ref());
            core.update(|state, cx| state.remote.on_answer(revision, answer, cx));
        });
    }

    fn on_answer(&mut self, revision: u64, answer: Answer, cx: &mut Cx<'_>) {
        self.polls.answered();
        if revision != self.revision {
            return;
        }
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                log::debug!("cannot read the remote state: {error}");
                if let PortError::RateLimited { retry_after } = error {
                    self.polls.hush(cx.now, retry_after);
                }
                self.polls.ask_after_failure(cx.now, self.remaining(cx.now));
                return;
            }
        };
        let told = Gist::of(answer.as_ref().map(|(state, _)| state), cx.now);
        if self.is_echo(&told) {
            self.echoes -= 1;
            self.polls.ask_after_command(cx.now);
            return;
        }
        self.heard = Some(told);
        self.echoes = 0;
        match answer {
            Some((state, upcoming)) => self.reconcile(state, upcoming, cx),
            None => self.detach(cx.now),
        }
        self.confirmed = self.belief.clone();
        self.polls.ask_later(cx.now, self.remaining(cx.now));
    }

    /// Whether the service has not noticed the last command yet: it repeats what it said before,
    /// or contradicts us and never said anything before.
    fn is_echo(&self, told: &Gist) -> bool {
        self.echoes > 0
            && !self.belief.gist().matches(told)
            && self.heard.as_ref().is_none_or(|heard| heard.matches(told))
    }

    /// What is left of the track being played.
    fn remaining(&self, now: Duration) -> Option<Duration> {
        let current = self.belief.queue.current().filter(|_| self.belief.wants_play())?;
        Some(current.track.duration.saturating_sub(self.belief.playhead().position_at(now)))
    }

    /// Believes what the device says.
    fn reconcile(&mut self, state: RemoteState, upcoming: Option<Vec<Track>>, cx: &mut Cx<'_>) {
        let remaining = self.remaining(cx.now);
        let expected = self.belief.playhead().position_at(cx.now);
        let belief = &mut self.belief;
        self.last_device = Some(state.device.id.clone());
        belief.device = Some(state.device);
        let Some(track) = state.track else {
            belief.set_motion(Motion::Paused, cx.now);
            belief.live = false;
            return;
        };
        let same_track = belief.queue.current_track() == Some(&track.id);
        if !belief.live && !state.playing && !same_track && belief.queue.current().is_some() {
            // The session waiting here is what the user sees and expects, not whatever the
            // device was doing the last time it was used.
            return;
        }
        if !same_track && belief.live && remaining.is_some_and(|left| left <= NEAR_THE_END) {
            cx.track_ended = true;
        }
        if !is_same_context(state.context.as_ref(), &belief.queue) || !belief.align(&track.id) {
            belief.adopt(state.context, track, upcoming.as_deref().unwrap_or_default());
        }
        if belief.queue.is_shuffled() != state.shuffle {
            // The real order is told by the device.
            belief.queue.edit().set_shuffled(state.shuffle, self.revision);
        }
        if belief.queue.repeat() != state.repeat {
            belief.queue.edit().set_repeat(state.repeat);
        }
        match upcoming {
            Some(tracks) => {
                belief.listen(tracks, &mut self.foreign_ids);
                self.order_known = true;
            }
            None if !same_track => {
                belief.forget_order();
                self.order_known = false;
            }
            // Back at the start: maybe the same track, listed twice.
            None if state.position + NEAR_THE_END < expected => self.order_known = false,
            None => {}
        }
        belief.live = true;
        belief.motion = if state.playing { Motion::Playing } else { Motion::Paused };
        belief.place(state.position, cx.now);
    }
}

/// Asks what is playing and, when it differs from what is `known`, what comes next.
fn ask(remote: &dyn RemotePlayer, known: Option<&(Option<TrackId>, bool)>) -> Answer {
    let Some(state) = remote.state()? else { return Ok(None) };
    let unchanged = known.is_some_and(|(track, shuffled)| {
        state.track.as_ref().map(|track| &track.id) == track.as_ref() && state.shuffle == *shuffled
    });
    // Without what comes next, the rest is still worth showing.
    let upcoming = if unchanged { None } else { remote.upcoming().ok() };
    Ok(Some((state, upcoming)))
}

/// The service does not name every context (liked tracks, plain lists): only a different name
/// means a different context.
fn is_same_context(context: Option<&PlayContext>, queue: &TrackedQueue) -> bool {
    context.is_none_or(|context| queue.context().and_then(PlayContext::uri) == context.uri())
}

impl Strategy for RemotePlayback {
    fn play(&mut self, selection: Selection, cx: &mut Cx<'_>) {
        let Selection { context, tracks, start, shuffled, seed } = selection;
        if context.uri().is_none() && !tracks.iter().any(|track| track.playable) {
            cx.notify(Notice::ActionFailed(PortError::NotFound));
            return;
        }
        let mode_known = self.belief.live;
        let new_mode = shuffled.filter(|on| *on != self.belief.queue.is_shuffled());
        let queue = self.belief.queue.edit();
        if let Some(on) = new_mode {
            queue.set_shuffled(on, seed);
        }
        queue.play(context, tracks, start, seed);
        self.belief.forget_order();
        self.belief.place(Duration::ZERO, cx.now);
        self.start(cx.now);
        if let (true, Some(on)) = (mode_known, new_mode) {
            self.issue(Command::SetShuffle(on));
        }
    }

    fn resume(&mut self, cx: &mut Cx<'_>) {
        if self.belief.wants_play() {
            return;
        }
        if self.belief.live {
            self.belief.set_motion(Motion::Playing, cx.now);
            self.issue(Command::Resume);
        } else {
            self.start(cx.now);
        }
    }

    fn pause(&mut self, cx: &mut Cx<'_>) {
        if !self.belief.wants_play() {
            return;
        }
        if self.search.is_some() {
            self.detach(cx.now);
        } else {
            self.belief.set_motion(Motion::Paused, cx.now);
            self.issue(Command::Pause);
        }
    }

    fn next(&mut self, cx: &mut Cx<'_>) {
        if self.belief.live {
            self.belief.skip();
            self.belief.place(Duration::ZERO, cx.now);
            self.belief.motion = Motion::Starting;
            self.order_known = false;
            self.issue(Command::Next);
        } else if self.belief.queue.travel(|queue| queue.advance(SkipReason::UserRequest)) {
            self.belief.place(Duration::ZERO, cx.now);
            self.start(cx.now);
        }
    }

    fn go_back(&mut self, cx: &mut Cx<'_>) {
        self.belief.go_back();
        self.belief.place(Duration::ZERO, cx.now);
        if self.belief.live {
            self.belief.motion = Motion::Starting;
            self.order_known = false;
            self.issue(Command::Previous);
        } else {
            self.start(cx.now);
        }
    }

    fn seek(&mut self, position: Duration, cx: &mut Cx<'_>) {
        self.belief.place(position, cx.now);
        if self.belief.live {
            self.issue(Command::Seek(position));
        }
    }

    fn set_shuffled(&mut self, on: bool, seed: u64, _: &mut Cx<'_>) {
        self.belief.queue.edit().set_shuffled(on, seed);
        self.belief.forget_order();
        self.order_known = false;
        if self.belief.live {
            self.issue(Command::SetShuffle(on));
        }
    }

    fn set_repeat(&mut self, repeat: RepeatMode, _: &mut Cx<'_>) {
        self.belief.queue.edit().set_repeat(repeat);
        if self.belief.live {
            self.issue(Command::SetRepeat(repeat));
        }
    }

    fn set_volume(&mut self, percent: u8, _: &mut Cx<'_>) {
        if let Some(Device { volume: Some(volume), .. }) = &mut self.belief.device {
            *volume = percent;
            self.issue(Command::SetVolume(percent));
        }
    }

    fn enqueue(&mut self, tracks: Vec<Arc<Track>>, place: Place, _: &mut Cx<'_>) {
        if !self.belief.live {
            self.belief.queue.enqueue_all(tracks, place);
            return;
        }
        let uris: Vec<MediaUri> = tracks.iter().map(|track| track.uri()).collect();
        // The service only knows how to add at the end.
        self.belief.queue.enqueue_all(tracks, Place::Last);
        self.order_known = false;
        for track in uris {
            self.issue(Command::Enqueue(track));
        }
    }

    fn edit(&mut self, edit: QueueEdit, _: &mut Cx<'_>) {
        // The service has no way to do it, which `capabilities` tells.
        log::debug!("ignored on a remote device: {edit:?}");
    }

    fn take_over(&mut self, session: Session, cx: &mut Cx<'_>) {
        self.epoch += 1;
        self.revision += 1;
        self.belief = Belief::waiting(session.queue, session.position, cx.now);
        self.confirmed = self.belief.clone();
        self.heard = None;
        self.polls.ask_now(cx.now);
        self.order_known = false;
        if session.playing {
            self.farewell = false;
            self.start(cx.now);
        }
    }

    fn hand_over(&mut self, cx: &mut Cx<'_>) -> Session {
        self.epoch += 1;
        self.revision += 1;
        let has_device = self.search.take().is_none();
        self.pending.clear();
        let playing = self.belief.wants_play();
        self.farewell |= playing && self.belief.live && has_device;
        self.confirmed = Belief::default();
        let belief = std::mem::take(&mut self.belief);
        let position = belief.playhead().position_at(cx.now);
        Session { queue: belief.queue, position, playing }
    }

    fn queue(&self) -> &TrackedQueue {
        &self.belief.queue
    }

    fn playhead(&self) -> Playhead {
        self.belief.playhead()
    }

    fn upcoming(&self) -> Upcoming {
        self.belief.upcoming()
    }

    fn output(&self) -> Output {
        Output::Remote(self.belief.device.clone())
    }

    fn volume(&self) -> Option<u8> {
        self.belief.device.as_ref()?.volume
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { edit_queue: false, audio_effects: false }
    }
}
