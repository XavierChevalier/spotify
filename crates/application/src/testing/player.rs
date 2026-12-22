use std::{
    collections::{HashMap, VecDeque},
    fmt,
    sync::Arc,
    time::Duration,
};

use parking_lot::Mutex;
use sillon_domain::{Device, DeviceId, EntryId, MediaUri, PlayContext, RepeatMode, Track, TrackId};

use super::sample;
use crate::ports::{
    AccessTokens, AudioEngine, AudioSettings, Clock, EngineEvent, EngineEventSink, MediaSession,
    MediaSessionState, PlayRequest, PlayerAppLauncher, PortError, PortResult, RadioProvider,
    RemotePlayer, RemoteState,
};

// --- In-app --------------------------------------------------------------------------------

/// What a [`FakeEngine`] was asked to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineLoad {
    pub entry: EntryId,
    pub track: TrackId,
    pub position: Duration,
    pub playing: bool,
}

/// An audio engine without audio: the test decides when tracks start, end and fail.
#[derive(Default)]
pub struct FakeEngine {
    sink: Mutex<Option<EngineEventSink>>,
    deck: Mutex<Deck>,
}

#[derive(Debug, Default)]
struct Deck {
    load: Option<EngineLoad>,
    next: Option<(EntryId, TrackId)>,
    volume: Option<f32>,
    settings: Option<AudioSettings>,
    broken: Option<PortError>,
}

impl fmt::Debug for FakeEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FakeEngine").field(&self.deck.lock()).finish()
    }
}

impl FakeEngine {
    /// Where events go. Without it they are lost.
    pub fn connect(&self, sink: EngineEventSink) {
        *self.sink.lock() = Some(sink);
    }

    pub fn load(&self) -> Option<EngineLoad> {
        self.deck.lock().load.clone()
    }

    /// Identifier of the loaded track, `"-"` when there is none.
    pub fn track(&self) -> String {
        self.load().map_or_else(|| "-".into(), |load| load.track.to_string())
    }

    pub fn is_playing(&self) -> bool {
        self.load().is_some_and(|load| load.playing)
    }

    /// Track declared to follow the current one.
    pub fn next(&self) -> Option<TrackId> {
        self.deck.lock().next.as_ref().map(|(_, track)| track.clone())
    }

    /// `None` until someone sets it.
    pub fn volume(&self) -> Option<f32> {
        self.deck.lock().volume
    }

    pub fn settings(&self) -> Option<AudioSettings> {
        self.deck.lock().settings.clone()
    }

    /// From now on every track fails with `error` as soon as it is loaded; `None` repairs.
    pub fn break_down(&self, error: Option<PortError>) {
        self.deck.lock().broken = error;
    }

    pub fn emit(&self, event: EngineEvent) {
        let sink = self.sink.lock().clone();
        if let Some(sink) = sink {
            sink(event);
        }
    }

    /// The loaded track becomes audible.
    pub fn start(&self) {
        self.report(|load| EngineEvent::Started { entry: load.entry, position: load.position });
    }

    /// The playhead moves by `time` and the engine reports it.
    pub fn play_for(&self, time: Duration) {
        if let Some(load) = &mut self.deck.lock().load {
            load.position += time;
        }
        self.report(|load| EngineEvent::Position { entry: load.entry, position: load.position });
    }

    pub fn need_next(&self) {
        self.report(|load| EngineEvent::NextNeeded { entry: load.entry });
    }

    /// The loaded track plays to its end; the declared one follows without a gap. Nothing
    /// happens while paused.
    pub fn finish(&self) {
        if !self.is_playing() {
            return;
        }
        let ended = {
            let mut deck = self.deck.lock();
            let ended = deck.load.take().map(|load| load.entry);
            deck.load = deck.next.take().map(|(entry, track)| EngineLoad {
                entry,
                track,
                position: Duration::ZERO,
                playing: true,
            });
            deck.load.is_none().then_some(ended).flatten()
        };
        match ended {
            Some(entry) => self.emit(EngineEvent::Finished { entry }),
            None => self.start(),
        }
    }

    /// The loaded track turns out to be unplayable.
    pub fn fail(&self, error: PortError) {
        self.report(|load| EngineEvent::Failed { entry: load.entry, error });
    }

    fn report(&self, event: impl FnOnce(EngineLoad) -> EngineEvent) {
        if let Some(load) = self.load() {
            self.emit(event(load));
        }
    }
}

impl AudioEngine for FakeEngine {
    fn load(&self, entry: EntryId, track: TrackId, position: Duration, play: bool) {
        let broken = {
            let mut deck = self.deck.lock();
            deck.load = Some(EngineLoad { entry, track, position, playing: play });
            deck.next = None;
            deck.broken.clone()
        };
        if let Some(error) = broken {
            self.emit(EngineEvent::Failed { entry, error });
        }
    }

    fn prepare(&self, next: Option<(EntryId, TrackId)>) {
        self.deck.lock().next = next;
    }

    fn play(&self) {
        if let Some(load) = &mut self.deck.lock().load {
            load.playing = true;
        }
    }

    fn pause(&self) {
        if let Some(load) = &mut self.deck.lock().load {
            load.playing = false;
        }
    }

    fn stop(&self) {
        let mut deck = self.deck.lock();
        deck.load = None;
        deck.next = None;
    }

    fn seek(&self, position: Duration) {
        if let Some(load) = &mut self.deck.lock().load {
            load.position = position;
        }
    }

    fn set_volume(&self, volume: f32) {
        self.deck.lock().volume = Some(volume);
    }

    fn configure(&self, settings: &AudioSettings) {
        self.deck.lock().settings = Some(settings.clone());
    }
}

// --- Remote --------------------------------------------------------------------------------

/// A small simulation of the service and its devices.
///
/// Tracks play in real (fake) time and follow each other. To act as another app of the same
/// account, call the [`RemotePlayer`] methods directly.
pub struct FakeRemote {
    clock: Arc<dyn Clock>,
    tokens: Mutex<Option<Arc<dyn AccessTokens>>>,
    service: Mutex<Service>,
}

#[derive(Debug, Default)]
struct Service {
    devices: Vec<Device>,
    session: Option<RemoteSession>,
    contents: HashMap<MediaUri, Vec<TrackId>>,
    next_failures: VecDeque<PortError>,
    outage: Option<PortError>,
    state_requests: usize,
    /// How many more answers are about the time before the last command.
    late_answers: usize,
    lateness: usize,
    before: Option<RemoteState>,
}

#[derive(Debug)]
struct RemoteSession {
    context: PlayContext,
    tracks: Vec<TrackId>,
    index: usize,
    /// Added by hand: plays before the rest of `tracks`.
    queued: VecDeque<TrackId>,
    current: TrackId,
    position: Duration,
    as_of: Duration,
    playing: bool,
    shuffle: bool,
    repeat: RepeatMode,
}

impl fmt::Debug for FakeRemote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FakeRemote").field(&self.service.lock()).finish()
    }
}

impl FakeRemote {
    /// How many upcoming tracks the service tells at most.
    const UPCOMING: usize = 20;

    /// No device yet: see [`add_device`](Self::add_device).
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock, tokens: Mutex::default(), service: Mutex::default() }
    }

    /// From now on, every call needs a token, as the service does.
    pub fn require_tokens(&self, tokens: Arc<dyn AccessTokens>) {
        *self.tokens.lock() = Some(tokens);
    }

    /// The device is switched on. Replaces the one with the same id.
    pub fn add_device(&self, device: Device) {
        self.remove_device(&device.id);
        self.service.lock().devices.push(device);
    }

    /// The device is switched off.
    pub fn remove_device(&self, id: &DeviceId) {
        self.service.lock().devices.retain(|device| device.id != *id);
    }

    /// Tells the service what a context holds, for requests that do not list its tracks.
    pub fn publish(&self, uri: MediaUri, tracks: &[Track]) {
        let ids = tracks.iter().map(|track| track.id.clone()).collect();
        self.service.lock().contents.insert(uri, ids);
    }

    /// The next call fails. Can be called several times to fail as many calls.
    pub fn fail_next(&self, error: PortError) {
        self.service.lock().next_failures.push_back(error);
    }

    /// Every call fails until `None` is given.
    pub fn set_outage(&self, error: Option<PortError>) {
        self.service.lock().outage = error;
    }

    /// After each of the next commands, that many answers still describe what was before it: the
    /// real service takes its time.
    pub fn answer_late(&self, answers: usize) {
        self.service.lock().lateness = answers;
    }

    /// How many times the playback state was asked for.
    pub fn state_requests(&self) -> usize {
        self.service.lock().state_requests
    }

    /// The track on the device and whether it is audible, `"-"` when nothing is active.
    pub fn track(&self) -> (String, bool) {
        let mut service = self.service.lock();
        service.catch_up(self.clock.monotonic());
        match &service.session {
            Some(session) if service.devices.iter().any(|device| device.active) => {
                (session.current.to_string(), session.playing)
            }
            _ => ("-".into(), false),
        }
    }

    fn call<T>(&self, act: impl FnOnce(&mut Service) -> PortResult<T>) -> PortResult<T> {
        let tokens = self.tokens.lock().clone();
        tokens.map_or(Ok(()), |tokens| tokens.access_token().map(drop))?;
        let mut service = self.service.lock();
        if let Some(error) = service.next_failures.pop_front().or_else(|| service.outage.clone()) {
            return Err(error);
        }
        service.catch_up(self.clock.monotonic());
        act(&mut service)
    }

    /// A call that changes something.
    fn command<T>(&self, act: impl FnOnce(&mut Service) -> PortResult<T>) -> PortResult<T> {
        self.call(|service| {
            service.before = service.state();
            service.late_answers = service.lateness;
            act(service)
        })
    }

    fn control(&self, act: impl FnOnce(&mut RemoteSession)) -> PortResult<()> {
        self.command(|service| {
            service.active_device()?;
            act(service.session.as_mut().ok_or(PortError::NoActiveDevice)?);
            Ok(())
        })
    }
}

impl Service {
    fn state(&self) -> Option<RemoteState> {
        let device = self.active_device().ok()?.clone();
        let session = self.session.as_ref()?;
        Some(RemoteState {
            device,
            track: Some(sample::track(session.current.as_str())),
            context: Some(session.context.clone()).filter(|context| context.uri().is_some()),
            position: session.position,
            playing: session.playing,
            shuffle: session.shuffle,
            repeat: session.repeat,
        })
    }

    fn active_device(&self) -> PortResult<&Device> {
        self.devices.iter().find(|device| device.active).ok_or(PortError::NoActiveDevice)
    }

    /// Plays what should have been played since the last call.
    fn catch_up(&mut self, now: Duration) {
        let Some(session) = &mut self.session else { return };
        let elapsed = now.saturating_sub(std::mem::replace(&mut session.as_of, now));
        if session.playing {
            session.position += elapsed;
            while session.playing && session.position >= sample::TRACK_DURATION {
                let excess = session.position.saturating_sub(sample::TRACK_DURATION);
                session.skip(session.repeat == RepeatMode::One);
                session.position = excess;
            }
        }
    }
}

impl RemoteSession {
    fn skip(&mut self, same: bool) {
        self.position = Duration::ZERO;
        if same {
            return;
        }
        if let Some(track) = self.queued.pop_front() {
            self.current = track;
            return;
        }
        self.index += 1;
        if self.index >= self.tracks.len() {
            self.index = 0;
            self.playing = self.repeat != RepeatMode::Off;
        }
        self.go_to_index();
    }

    fn go_to_index(&mut self) {
        if let Some(track) = self.tracks.get(self.index) {
            self.current = track.clone();
        }
        self.position = Duration::ZERO;
    }

    fn upcoming(&self) -> impl Iterator<Item = &TrackId> {
        self.queued.iter().chain(self.tracks.iter().skip(self.index + 1))
    }
}

impl RemotePlayer for FakeRemote {
    fn state(&self) -> PortResult<Option<RemoteState>> {
        self.service.lock().state_requests += 1;
        self.call(|service| {
            if service.late_answers > 0 {
                service.late_answers -= 1;
                return Ok(service.before.clone());
            }
            Ok(service.state())
        })
    }

    fn devices(&self) -> PortResult<Vec<Device>> {
        self.call(|service| Ok(service.devices.clone()))
    }

    fn upcoming(&self) -> PortResult<Vec<Track>> {
        self.call(|service| {
            let session = service.session.as_ref().ok_or(PortError::NoActiveDevice)?;
            let next = session.upcoming().take(Self::UPCOMING);
            Ok(next.map(|id| sample::track(id.as_str())).collect())
        })
    }

    fn transfer(&self, device: &DeviceId, play: bool) -> PortResult<()> {
        self.command(|service| {
            if !service.devices.iter().any(|known| known.id == *device) {
                return Err(PortError::NotFound);
            }
            for known in &mut service.devices {
                known.active = known.id == *device;
            }
            if let Some(session) = &mut service.session {
                session.playing |= play;
            }
            Ok(())
        })
    }

    fn play(&self, request: &PlayRequest) -> PortResult<()> {
        let now = self.clock.monotonic();
        self.command(|service| {
            service.active_device()?;
            let known = request.context.uri().and_then(|uri| service.contents.get(&uri).cloned());
            let tracks = known.unwrap_or_else(|| request.tracks.clone());
            let index = match &request.start {
                Some(start) => tracks.iter().position(|track| track == start),
                None => Some(0),
            };
            let (index, current) = index
                .and_then(|index| Some((index, tracks.get(index)?.clone())))
                .ok_or(PortError::NotFound)?;
            let before = service.session.take();
            service.session = Some(RemoteSession {
                context: request.context.clone(),
                tracks,
                index,
                queued: before.as_ref().map(|old| old.queued.clone()).unwrap_or_default(),
                current,
                position: request.position,
                as_of: now,
                playing: true,
                shuffle: before.as_ref().is_some_and(|old| old.shuffle),
                repeat: before.map(|old| old.repeat).unwrap_or_default(),
            });
            Ok(())
        })
    }

    fn resume(&self) -> PortResult<()> {
        self.control(|session| session.playing = true)
    }

    fn pause(&self) -> PortResult<()> {
        self.control(|session| session.playing = false)
    }

    fn next(&self) -> PortResult<()> {
        self.control(|session| {
            session.playing = true;
            session.skip(false);
        })
    }

    fn previous(&self) -> PortResult<()> {
        self.control(|session| {
            session.playing = true;
            session.index = session.index.saturating_sub(1);
            session.go_to_index();
        })
    }

    fn seek(&self, position: Duration) -> PortResult<()> {
        self.control(|session| session.position = position)
    }

    /// "Shuffles" by reversing what follows: predictable, and unlike any order the app guesses.
    fn set_shuffle(&self, on: bool) -> PortResult<()> {
        self.control(|session| {
            if session.shuffle != on {
                session.shuffle = on;
                let following = (session.index + 1).min(session.tracks.len());
                session.tracks[following..].reverse();
            }
        })
    }

    fn set_repeat(&self, mode: RepeatMode) -> PortResult<()> {
        self.control(|session| session.repeat = mode)
    }

    fn set_volume(&self, percent: u8) -> PortResult<()> {
        self.command(|service| {
            let active = service.devices.iter_mut().find(|device| device.active);
            active.ok_or(PortError::NoActiveDevice)?.volume = Some(percent);
            Ok(())
        })
    }

    fn enqueue(&self, track: &MediaUri) -> PortResult<()> {
        let MediaUri::Track(id) = track else { return Err(PortError::Unsupported) };
        self.control(|session| session.queued.push_back(id.clone()))
    }
}

// --- Around the player ---------------------------------------------------------------------

/// The official player app, as seen from Sillon: something that can be launched.
#[derive(Debug)]
pub struct FakePlayerApp {
    installed: bool,
    launches: Mutex<usize>,
}

impl FakePlayerApp {
    pub fn installed() -> Self {
        Self { installed: true, launches: Mutex::new(0) }
    }

    pub fn missing() -> Self {
        Self { installed: false, launches: Mutex::new(0) }
    }

    pub fn launches(&self) -> usize {
        *self.launches.lock()
    }
}

impl PlayerAppLauncher for FakePlayerApp {
    fn launch(&self) -> PortResult<()> {
        if !self.installed {
            return Err(PortError::Unsupported);
        }
        *self.launches.lock() += 1;
        Ok(())
    }
}

/// Remembers what the system would show.
#[derive(Debug, Default)]
pub struct FakeMediaSession(Mutex<Option<MediaSessionState>>);

impl FakeMediaSession {
    /// What is on the lock screen now, `None` when there is no session.
    pub fn shown(&self) -> Option<MediaSessionState> {
        self.0.lock().clone()
    }
}

impl MediaSession for FakeMediaSession {
    fn publish(&self, state: Option<&MediaSessionState>) {
        *self.0.lock() = state.cloned();
    }
}

/// Suggests the same tracks whatever the seed.
#[derive(Debug)]
pub struct FakeRadio {
    answer: Mutex<PortResult<Vec<Track>>>,
    seeds: Mutex<Vec<MediaUri>>,
}

impl FakeRadio {
    pub fn suggesting(tracks: Vec<Track>) -> Self {
        Self { answer: Mutex::new(Ok(tracks)), seeds: Mutex::default() }
    }

    pub fn failing(error: PortError) -> Self {
        Self { answer: Mutex::new(Err(error)), seeds: Mutex::default() }
    }

    pub fn answer_with(&self, answer: PortResult<Vec<Track>>) {
        *self.answer.lock() = answer;
    }

    /// What suggestions were asked for, oldest first.
    pub fn seeds(&self) -> Vec<MediaUri> {
        self.seeds.lock().clone()
    }
}

impl RadioProvider for FakeRadio {
    fn similar_tracks(&self, seed: &MediaUri) -> PortResult<Vec<Track>> {
        self.seeds.lock().push(seed.clone());
        self.answer.lock().clone()
    }
}
