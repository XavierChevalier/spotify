use std::{collections::VecDeque, fmt, sync::Arc, thread};

use parking_lot::{Condvar, Mutex};
use sillon_application::ports::{Job, JobRunner};

/// Which waiting job a free worker takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    OldestFirst,
    /// For artwork: what was asked last is what the user is looking at.
    NewestFirst,
}

struct State {
    waiting: VecDeque<Job>,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    order: Order,
}

/// A fixed set of threads. Dropping it lets the running jobs end and forgets the waiting ones.
pub struct WorkerPool {
    shared: Arc<Shared>,
}

impl fmt::Debug for WorkerPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerPool").field("order", &self.shared.order).finish_non_exhaustive()
    }
}

impl WorkerPool {
    pub fn new(name: &str, workers: usize, order: Order) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { waiting: VecDeque::new(), closed: false }),
            wake: Condvar::new(),
            order,
        });
        let pool = Self { shared };
        for index in 0..workers {
            let shared = pool.shared.clone();
            thread::Builder::new().name(format!("{name}-{index}")).spawn(move || work(&shared))?;
        }
        Ok(pool)
    }
}

impl JobRunner for WorkerPool {
    fn run(&self, job: Job) {
        self.shared.state.lock().waiting.push_back(job);
        self.shared.wake.notify_one();
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.closed = true;
        let forgotten = std::mem::take(&mut state.waiting);
        drop(state);
        self.shared.wake.notify_all();
        // Outside the lock: dropping a job runs the destructors of what it captured.
        drop(forgotten);
    }
}

fn work(shared: &Shared) {
    loop {
        let job = {
            let mut state = shared.state.lock();
            loop {
                if state.closed {
                    return;
                }
                let next = match shared.order {
                    Order::OldestFirst => state.waiting.pop_front(),
                    Order::NewestFirst => state.waiting.pop_back(),
                };
                match next {
                    Some(job) => break job,
                    None => shared.wake.wait(&mut state),
                }
            }
        };
        job();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, mpsc};

    use super::*;

    /// One worker held by a first job, so that the others wait together.
    fn order_of_execution(order: Order) -> Vec<u32> {
        let pool = WorkerPool::new("test", 1, order).expect("threads");
        let gate = Arc::new(Barrier::new(2));
        let started = Arc::new(Barrier::new(2));
        pool.run(Box::new({
            let (gate, started) = (gate.clone(), started.clone());
            move || {
                started.wait();
                gate.wait();
            }
        }));
        started.wait();
        let (sender, results) = mpsc::channel();
        for number in 1..=3 {
            let sender = sender.clone();
            pool.run(Box::new(move || sender.send(number).expect("the test is waiting")));
        }
        drop(sender);
        gate.wait();
        results.iter().take(3).collect()
    }

    #[test]
    fn jobs_run_in_the_order_they_were_given() {
        assert_eq!(order_of_execution(Order::OldestFirst), [1, 2, 3]);
    }

    #[test]
    fn the_most_recent_artwork_is_fetched_first() {
        assert_eq!(order_of_execution(Order::NewestFirst), [3, 2, 1]);
    }

    #[test]
    fn jobs_run_at_the_same_time_up_to_the_number_of_workers() {
        let pool = WorkerPool::new("test", 3, Order::OldestFirst).expect("threads");
        // Each job waits for the two others: with fewer threads this would never end.
        let meeting = Arc::new(Barrier::new(3));
        let (sender, done) = mpsc::channel();
        for _ in 0..3 {
            let (meeting, sender) = (meeting.clone(), sender.clone());
            pool.run(Box::new(move || {
                meeting.wait();
                sender.send(()).expect("the test is waiting");
            }));
        }
        assert_eq!(done.iter().take(3).count(), 3);
    }

    #[test]
    fn dropping_the_pool_forgets_what_was_waiting() {
        let pool = WorkerPool::new("test", 0, Order::OldestFirst).expect("no thread");
        let (sender, results) = mpsc::channel::<()>();
        pool.run(Box::new(move || drop(sender)));
        drop(pool);
        assert!(results.recv().is_err(), "the job and its sender are gone");
    }
}
