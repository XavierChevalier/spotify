use std::collections::VecDeque;

use parking_lot::Mutex;

use crate::ports::Job;

/// What a change of state entails: writes, events, callbacks.
#[derive(Default)]
pub(crate) struct Effects(VecDeque<Job>);

impl Effects {
    pub fn push(&mut self, effect: impl FnOnce() + Send + 'static) {
        self.0.push_back(Box::new(effect));
    }
}

struct Inner<S> {
    state: S,
    effects: Effects,
    running: bool,
}

/// State shared between threads, whose changes have effects outside.
///
/// A change is decided under the lock; its effects run after the lock is released, one at a time
/// and in the order of the changes. So a port, a sink or a callback is never called with the lock
/// held, and storage and listeners still end up agreeing with the state.
///
/// When another thread is already running effects it also takes care of the new ones: they may then
/// happen shortly after [`update`](Self::update) returns.
pub(crate) struct Sequencer<S>(Mutex<Inner<S>>);

impl<S> Sequencer<S> {
    pub fn new(state: S) -> Self {
        Self(Mutex::new(Inner { state, effects: Effects::default(), running: false }))
    }

    pub fn read<R>(&self, look: impl FnOnce(&S) -> R) -> R {
        look(&self.0.lock().state)
    }

    pub fn update<R>(&self, change: impl FnOnce(&mut S, &mut Effects) -> R) -> R {
        let (result, already_running) = {
            let inner = &mut *self.0.lock();
            let result = change(&mut inner.state, &mut inner.effects);
            (result, std::mem::replace(&mut inner.running, true))
        };
        if !already_running {
            self.run_effects();
        }
        result
    }

    fn run_effects(&self) {
        loop {
            let effect = {
                let mut inner = self.0.lock();
                let next = inner.effects.0.pop_front();
                inner.running = next.is_some();
                next
            };
            match effect {
                Some(effect) => effect(),
                None => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use super::*;

    #[test]
    fn effects_run_in_order_after_the_change() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sequencer = Arc::new(Sequencer::new(0));
        let (outer, inner) = (Arc::clone(&log), Arc::clone(&log));
        let nested = Arc::clone(&sequencer);
        sequencer.update(|state, effects| {
            *state = 1;
            effects.push(move || {
                // The lock is free here, and what this change entails waits for its turn.
                nested.update(|state, effects| {
                    *state += 1;
                    effects.push(move || inner.lock().push("third"));
                });
                outer.lock().push("first");
            });
            let log = Arc::clone(&log);
            effects.push(move || log.lock().push("second"));
        });
        assert_eq!(*log.lock(), ["first", "second", "third"]);
        assert_eq!(sequencer.read(|state| *state), 2);
    }

    #[test]
    fn effects_follow_the_order_of_the_changes_across_threads() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sequencer = Sequencer::new(0);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..200 {
                        let seen = Arc::clone(&seen);
                        sequencer.update(|state, effects| {
                            *state += 1;
                            let value = *state;
                            effects.push(move || seen.lock().push(value));
                        });
                    }
                });
            }
        });
        assert_eq!(*seen.lock(), (1..=800).collect::<Vec<_>>());
    }
}
