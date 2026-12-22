//! Behavior of the player, seen from outside: commands in, events and sound out.

mod autoplay;
mod concurrency;
mod focus;
mod in_app;
mod media_session;
mod persistence;
mod properties;
mod remote;
mod sleep;
mod switching;

use std::{sync::Arc, time::Duration};

use sillon_domain::{EntryId, PlayContext};

use super::{Player, PlayerPorts};
use crate::{
    AppEvent, EventSink, Notice, PlaybackSnapshot, PlaybackStatus,
    ports::{Clock, JobRunner, PortError, SessionActivity},
    testing::{
        FakeClock, FakeEngine, FakeMediaSession, FakePlayerApp, FakeRadio, FakeRemote,
        FixedEntropy, InlineJobs, MemoryState, RecordedEvents, sample,
    },
};

pub(super) const fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

pub(super) fn album() -> PlayContext {
    PlayContext::Album("al".into())
}

/// A player and the world around it.
pub(super) struct Rig {
    pub clock: Arc<FakeClock>,
    pub engine: Arc<FakeEngine>,
    pub remote: Arc<FakeRemote>,
    pub radio: Arc<FakeRadio>,
    pub store: Arc<MemoryState>,
    pub session: Arc<FakeMediaSession>,
    pub app: Arc<FakePlayerApp>,
    pub events: RecordedEvents,
    pub player: Player,
}

/// What differs from one rig to another.
pub(super) struct Setup {
    pub jobs: Arc<dyn JobRunner>,
    pub store: Arc<MemoryState>,
    pub app: FakePlayerApp,
    pub events: Option<EventSink>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            jobs: Arc::new(InlineJobs),
            store: Arc::default(),
            app: FakePlayerApp::installed(),
            events: None,
        }
    }
}

impl Setup {
    pub fn build(self) -> Rig {
        let clock = Arc::new(FakeClock::default());
        let engine = Arc::new(FakeEngine::default());
        let remote = Arc::new(FakeRemote::new(clock.clone()));
        let radio = Arc::new(FakeRadio::failing(PortError::Unsupported));
        let session = Arc::new(FakeMediaSession::default());
        let app = Arc::new(self.app);
        let events = RecordedEvents::default();
        let player = Player::new(PlayerPorts {
            clock: clock.clone(),
            entropy: Arc::new(FixedEntropy::default()),
            jobs: self.jobs,
            engine: engine.clone(),
            remote: remote.clone(),
            radio: radio.clone(),
            store: self.store.clone(),
            media_session: session.clone(),
            launcher: app.clone(),
            events: self.events.unwrap_or_else(|| events.sink()),
        });
        let listener = player.clone();
        engine.connect(Arc::new(move |event| listener.on_engine_event(event)));
        Rig { clock, engine, remote, radio, store: self.store, session, app, events, player }
    }
}

impl Rig {
    /// Plays by itself.
    pub fn in_app() -> Self {
        let rig = Setup::default().build();
        rig.player.set_in_app_enabled(true);
        rig
    }

    /// Drives the speaker "sp", which is active and silent.
    pub fn remote() -> Self {
        let rig = Setup::default().build();
        rig.remote.add_device(sample::device("sp"));
        rig
    }

    /// Plays the tracks of an album from `start`; in-app, the first one becomes audible.
    pub fn play(&self, ids: &str, start: usize) {
        self.player.play(album(), sample::tracks(ids), Some(start), None);
        self.engine.start();
    }

    pub fn snapshot(&self) -> Arc<PlaybackSnapshot> {
        self.player.snapshot()
    }

    /// What the system is told, `None` without a media session.
    pub fn activity(&self) -> Option<SessionActivity> {
        self.session.shown().map(|shown| shown.activity)
    }

    pub fn status(&self) -> PlaybackStatus {
        self.snapshot().status
    }

    /// Identifier of the current track, `"-"` when there is none.
    pub fn current(&self) -> String {
        current(&self.snapshot())
    }

    pub fn upcoming(&self) -> String {
        let snapshot = self.snapshot();
        let ids: Vec<_> = snapshot.upcoming.iter().map(|entry| entry.track.id.as_str()).collect();
        ids.join(" ")
    }

    pub fn position(&self) -> Duration {
        self.snapshot().position_at(self.clock.monotonic())
    }

    pub fn entry(&self, track: &str) -> EntryId {
        let snapshot = self.snapshot();
        let mut entries = snapshot.upcoming.iter().chain(&snapshot.current);
        entries.find(|entry| entry.track.id.as_str() == track).expect("in the queue").id
    }

    /// Time passes, and the runtime ticks every second.
    pub fn wait(&self, seconds: u64) {
        for _ in 0..seconds {
            self.clock.advance(secs(1));
            self.player.tick();
        }
    }

    /// Notices received since the last call. Forgets the other events.
    pub fn notices(&self) -> Vec<Notice> {
        let notice = |event| match event {
            AppEvent::Notice(notice) => Some(notice),
            _ => None,
        };
        self.events.take().into_iter().filter_map(notice).collect()
    }

    /// Snapshots received since the last call. Forgets the other events.
    pub fn snapshots(&self) -> Vec<Arc<PlaybackSnapshot>> {
        let snapshot = |event| match event {
            AppEvent::Playback(snapshot) => Some(snapshot),
            _ => None,
        };
        self.events.take().into_iter().filter_map(snapshot).collect()
    }
}

pub(super) fn current(snapshot: &PlaybackSnapshot) -> String {
    snapshot.current.as_ref().map_or_else(|| "-".into(), |entry| entry.track.id.to_string())
}

pub(super) fn unavailable(track: &str) -> Notice {
    Notice::TrackUnavailable { title: sample::track(track).title }
}
