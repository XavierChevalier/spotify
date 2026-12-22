use std::{fmt, sync::Arc, time::Duration};

use sillon_domain::{Device, DeviceId, EntryId, PlayContext, RepeatMode, Track, TrackId};

use super::{
    PlaybackMode, SleepTimer,
    core::Core,
    journal::Saved,
    remote::RemotePlayback,
    state::State,
    strategy::{Place, QueueEdit, Selection},
};
use crate::{
    EventSink, PlaybackSnapshot,
    ports::{
        AudioEngine, Clock, EngineEvent, Entropy, JobRunner, MediaCommand, MediaSession,
        PlayerAppLauncher, PortResult, RadioProvider, RemotePlayer, StateStore,
    },
};

/// What a [`Player`] needs from the outside.
pub struct PlayerPorts {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub jobs: Arc<dyn JobRunner>,
    pub engine: Arc<dyn AudioEngine>,
    pub remote: Arc<dyn RemotePlayer>,
    pub radio: Arc<dyn RadioProvider>,
    pub store: Arc<dyn StateStore>,
    pub media_session: Arc<dyn MediaSession>,
    pub launcher: Arc<dyn PlayerAppLauncher>,
    pub events: EventSink,
}

impl fmt::Debug for PlayerPorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayerPorts").finish_non_exhaustive()
    }
}

/// Plays music, in-app or on a remote device, behind one set of commands.
///
/// A cheap handle on shared state. Every method can be called from any thread, including from the
/// event sink and from ports, and returns at once. Results come as
/// [`AppEvent::Playback`](crate::AppEvent::Playback) and [`AppEvent::Notice`](crate::AppEvent::Notice).
///
/// The composition root has three duties: route the events of the audio engine to
/// [`on_engine_event`](Self::on_engine_event), call [`restore`](Self::restore) once at start-up and
/// [`tick`](Self::tick) about once a second.
#[derive(Clone)]
pub struct Player(Arc<Core>);

impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Player").field(&self.snapshot()).finish()
    }
}

impl Player {
    pub fn new(ports: PlayerPorts) -> Self {
        Self(Arc::new(Core::new(ports)))
    }

    /// The last snapshot sent to the event sink.
    pub fn snapshot(&self) -> Arc<PlaybackSnapshot> {
        self.0.read(|state| Arc::clone(state.publisher.snapshot()))
    }

    // --- Transport -------------------------------------------------------------------------

    /// Plays `tracks` from index `start` (`None`: wherever the play order begins).
    /// `shuffled: None` keeps the current mode. `tracks` may be empty when their list is hidden
    /// by the service: a remote device can still play the context as a whole.
    pub fn play(
        &self,
        context: PlayContext,
        tracks: Vec<Track>,
        start: Option<usize>,
        shuffled: Option<bool>,
    ) {
        let tracks = tracks.into_iter().map(Arc::new).collect();
        let seed = self.0.ports.entropy.seed();
        let selection = Selection { context, tracks, start, shuffled, seed };
        self.0.update(|state, cx| state.play(selection, cx));
    }

    /// Plays from where it was paused.
    pub fn resume(&self) {
        self.0.update(State::resume);
    }

    pub fn pause(&self) {
        self.0.update(State::pause);
    }

    pub fn toggle(&self) {
        self.0.update(State::toggle);
    }

    pub fn next(&self) {
        self.0.update(State::next);
    }

    /// Restarts the track when more than three seconds in, else goes to the previous one.
    pub fn previous(&self) {
        self.0.update(State::previous);
    }

    /// Positions past the end mean the end.
    pub fn seek(&self, position: Duration) {
        self.0.update(|state, cx| state.seek(position, cx));
    }

    pub fn set_shuffled(&self, on: bool) {
        let seed = self.0.ports.entropy.seed();
        self.0.update(|state, cx| state.set_shuffled(on, seed, cx));
    }

    pub fn set_repeat(&self, repeat: RepeatMode) {
        self.0.update(|state, cx| state.set_repeat(repeat, cx));
    }

    /// Off, all, one, off…
    pub fn cycle_repeat(&self) {
        self.0.update(State::cycle_repeat);
    }

    /// 0 to 100. Does nothing when the output has no volume of its own.
    pub fn set_volume(&self, percent: u8) {
        self.0.update(|state, cx| state.set_volume(percent, cx));
    }

    // --- Queue -----------------------------------------------------------------------------

    /// Adds tracks after those already added by hand.
    pub fn enqueue(&self, tracks: Vec<Track>) {
        self.0.update(|state, cx| state.enqueue(tracks, Place::Last, cx));
    }

    /// Adds tracks right after the current one. A remote device can only add them after those
    /// already added by hand.
    pub fn enqueue_next(&self, tracks: Vec<Track>) {
        self.0.update(|state, cx| state.enqueue(tracks, Place::Next, cx));
    }

    /// Editing works when [`Capabilities::edit_queue`](crate::Capabilities) says so.
    pub fn remove(&self, entry: EntryId) {
        self.edit(QueueEdit::Remove(entry));
    }

    /// Moves an entry to index `to` of the upcoming list.
    pub fn move_entry(&self, entry: EntryId, to: usize) {
        self.edit(QueueEdit::Move { entry, to });
    }

    /// Plays an upcoming entry now.
    pub fn jump_to(&self, entry: EntryId) {
        self.edit(QueueEdit::JumpTo(entry));
    }

    /// Removes everything added by hand.
    pub fn clear_manual(&self) {
        self.edit(QueueEdit::ClearManual);
    }

    fn edit(&self, edit: QueueEdit) {
        self.0.update(|state, cx| state.edit(edit, cx));
    }

    /// Plays `seed`, then tracks that resemble it.
    pub fn start_radio(&self, seed: Track) {
        let shuffle_seed = self.0.ports.entropy.seed();
        self.0.update(|state, cx| state.start_radio(seed, shuffle_seed, cx));
    }

    // --- Where the sound comes out ---------------------------------------------------------

    pub fn mode(&self) -> PlaybackMode {
        self.0.read(|state| state.choice.mode())
    }

    /// Music that is playing continues on the output the new mode leads to.
    pub fn set_mode(&self, mode: PlaybackMode) {
        self.0.update(|state, cx| state.set_mode(mode, cx));
    }

    /// Whether the user opted in to in-app playback and the session it needs exists. Without it
    /// playback is always remote. Off at first.
    pub fn set_in_app_enabled(&self, enabled: bool) {
        self.0.update(|state, cx| state.set_in_app_enabled(enabled, cx));
    }

    /// Whether the service refused in-app playback to this account since the start.
    pub fn is_in_app_refused(&self) -> bool {
        self.0.read(|state| state.choice.refused)
    }

    /// Lists the devices of the account. `done` is called from a job.
    pub fn devices(&self, done: impl FnOnce(PortResult<Vec<Device>>) + Send + 'static) {
        let core = Arc::clone(&self.0);
        self.0.ports.jobs.run(Box::new(move || {
            let devices = core.ports.remote.devices();
            if let Ok(devices) = &devices {
                core.update(|state, _| state.remote.set_known_devices(devices.clone()));
            }
            done(devices);
        }));
    }

    /// Continues on a device, whatever the mode, until [`transfer_here`](Self::transfer_here) or
    /// [`set_mode`](Self::set_mode).
    pub fn transfer(&self, device: DeviceId) {
        self.0.update(|state, cx| state.transfer(device, cx));
    }

    /// Continues in-app, if the mode and the account allow it.
    pub fn transfer_here(&self) {
        self.0.update(State::transfer_here);
    }

    // --- Settings and surroundings ---------------------------------------------------------

    /// Whether to go on with similar tracks when a context ends. On at first. Remote devices
    /// follow their own setting.
    pub fn set_autoplay(&self, on: bool) {
        self.0.update(|state, _| state.radio.autoplay = on);
    }

    /// `None` turns the timer off.
    pub fn set_sleep_timer(&self, timer: Option<SleepTimer>) {
        self.0.update(|state, cx| state.set_sleep_timer(timer, cx.now));
    }

    /// Whether the app is visible: remote devices are watched less closely when it is not.
    pub fn set_foreground(&self, visible: bool) {
        self.0.update(|state, cx| state.remote.set_foreground(visible, cx.now));
    }

    /// Tells whether `track` is in the library, for the media session.
    pub fn set_liked(&self, track: &TrackId, liked: bool) {
        self.0.update(|state, _| state.publisher.set_liked(track, liked));
    }

    /// Obeys the system. [`MediaCommand::ToggleLike`] is not about playback and does nothing.
    pub fn handle(&self, command: MediaCommand) {
        self.0.update(|state, cx| state.handle(command, cx));
    }

    // --- Life cycle ------------------------------------------------------------------------

    /// Finds the queue, position and mode of the last run, paused. Does not use the network.
    pub fn restore(&self) {
        let core = Arc::clone(&self.0);
        self.0.ports.jobs.run(Box::new(move || {
            let saved = Saved::load(&*core.ports.store);
            core.update(|state, cx| state.restore(saved, cx));
        }));
    }

    /// Stops and forgets the queue, including the saved one (sign-out).
    pub fn reset(&self) {
        self.0.update(State::reset);
    }

    /// Same as [`reset`](Self::reset) for good, then runs `then`: telling a device to stop takes
    /// the account that is about to go.
    pub fn leave(&self, then: impl FnOnce() + Send + 'static) {
        if self.0.update(State::leave) {
            let core = Arc::clone(&self.0);
            self.0.ports.jobs.run(Box::new(move || {
                RemotePlayback::say_farewell(&*core.ports.remote);
                then();
            }));
        } else {
            then();
        }
    }

    pub fn on_engine_event(&self, event: EngineEvent) {
        self.0.update(|state, cx| state.on_engine_event(event, cx));
    }

    /// Lets time-driven rules apply. To be called about once a second.
    pub fn tick(&self) {
        self.0.update(State::tick);
    }
}
