use std::{io, thread};

use crossbeam_channel::{Sender, unbounded};
use sillon_application::ports::{Job, JobRunner};

/// One for each of the two tracks of a crossfade, and two that may be stuck on tracks the user
/// already skipped: a slow network then does not delay the track he wants.
const WORKERS: usize = 4;

/// The threads that wait for the network, so that the engine thread never does.
#[derive(Debug)]
pub(super) struct Workers(Sender<Job>);

impl Workers {
    /// The threads end by themselves when this is dropped, after the job they are doing.
    pub fn start() -> io::Result<Self> {
        let (sender, jobs) = unbounded::<Job>();
        for number in 1..=WORKERS {
            let jobs = jobs.clone();
            thread::Builder::new().name(format!("sillon-audio-{number}")).spawn(move || {
                for job in jobs {
                    job();
                }
            })?;
        }
        Ok(Self(sender))
    }
}

impl JobRunner for Workers {
    fn run(&self, job: Job) {
        // Fails only if every worker is gone, which cannot happen before `self` is.
        if self.0.send(job).is_err() {
            log::error!("no audio worker left");
        }
    }
}
