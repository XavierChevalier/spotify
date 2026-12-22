//! Concurrency of the player: a lock around the state, and calls to the outside made after it.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use parking_lot::Mutex;

use super::{PlayerPorts, sleep::Sleep, state::State};
use crate::{AppEvent, Notice, ports::AudioEngine};

/// A call to the outside, decided under the lock and made after its release.
pub(super) type Effect = Box<dyn FnOnce(&Arc<Core>) + Send>;

pub(super) struct Core {
    pub ports: PlayerPorts,
    state: Mutex<Guarded>,
}

struct Guarded {
    state: State,
    outbox: VecDeque<Effect>,
    /// A thread is emptying `outbox`. It takes care of what others add meanwhile, which keeps
    /// effects in the order they were decided.
    delivering: bool,
}

/// What a decision can look at, and how it acts.
pub(super) struct Cx<'a> {
    /// Monotonic time of the change.
    pub now: Duration,
    pub sleep: Option<Sleep>,
    /// Similar tracks are on their way: the end of the queue is not the end of the music.
    pub more_coming: bool,
    /// Set by a strategy when a track came to its end by itself.
    pub track_ended: bool,
    outbox: &'a mut VecDeque<Effect>,
}

impl Core {
    pub fn new(ports: PlayerPorts) -> Self {
        let state = State::new();
        let guarded = Guarded { state, outbox: VecDeque::new(), delivering: false };
        Self { ports, state: Mutex::new(guarded) }
    }

    pub fn read<R>(&self, look: impl FnOnce(&State) -> R) -> R {
        look(&self.state.lock().state)
    }

    /// Changes the state, draws the consequences, then calls the outside.
    pub fn update<R>(self: &Arc<Self>, change: impl FnOnce(&mut State, &mut Cx<'_>) -> R) -> R {
        let now = self.ports.clock.monotonic();
        let result = {
            let Guarded { state, outbox, .. } = &mut *self.state.lock();
            let mut cx = Cx {
                now,
                sleep: state.sleep(),
                more_coming: state.is_fetching_more(),
                track_ended: false,
                outbox,
            };
            let result = change(state, &mut cx);
            state.settle(&mut cx);
            result
        };
        self.deliver();
        result
    }

    fn deliver(self: &Arc<Self>) {
        if std::mem::replace(&mut self.state.lock().delivering, true) {
            return;
        }
        loop {
            let effect = {
                let mut guarded = self.state.lock();
                let effect = guarded.outbox.pop_front();
                guarded.delivering = effect.is_some();
                effect
            };
            let Some(effect) = effect else { return };
            effect(self);
        }
    }
}

impl Cx<'_> {
    pub fn run(&mut self, effect: impl FnOnce(&Arc<Core>) + Send + 'static) {
        self.outbox.push_back(Box::new(effect));
    }

    pub fn engine(&mut self, call: impl FnOnce(&dyn AudioEngine) + Send + 'static) {
        self.run(move |core| call(&*core.ports.engine));
    }

    pub fn notify(&mut self, notice: Notice) {
        self.run(move |core| (core.ports.events)(AppEvent::Notice(notice)));
    }

    /// For calls that may be slow.
    pub fn job(&mut self, job: impl FnOnce(&Arc<Core>) + Send + 'static) {
        self.run(move |core| {
            let core_of_job = Arc::clone(core);
            core.ports.jobs.run(Box::new(move || job(&core_of_job)));
        });
    }
}
