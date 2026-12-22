//! The engine behind the port: threads, commands and events around the [mixer](crate::mixer).

mod core;
mod feed;
mod line;
#[cfg(test)]
mod tests;
mod timeline;
mod workers;

use std::{
    io,
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use crossbeam_channel::unbounded;
use sillon_application::ports::{AudioEngine, AudioSettings, EngineEventSink, TrackStreams};
use sillon_domain::{EntryId, TrackId};

use self::{
    core::{Core, Mailer, Message, Outside},
    workers::Workers,
};
use crate::output::OutputDevice;

/// Plays tracks on this device. See [`AudioEngine`] for the contract.
///
/// Dropping it stops the sound and ends its threads.
#[derive(Debug)]
pub struct Engine {
    mailer: Mailer,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// Starts the threads. The device is opened when there is something to play.
    ///
    /// `events` is called from the engine thread and has to return quickly. It may send commands
    /// back to the engine.
    pub fn start(
        streams: Arc<dyn TrackStreams>,
        device: Box<dyn OutputDevice>,
        events: EngineEventSink,
    ) -> io::Result<Self> {
        let jobs = Arc::new(Workers::start()?);
        let (sender, inbox) = unbounded();
        let engine_sender = sender.clone();
        let thread = thread::Builder::new().name("sillon-audio".into()).spawn(move || {
            let outside = Outside { streams, jobs, device, events };
            let mut core = Core::new(outside, engine_sender, inbox);
            while core.step() {
                // Woken up by a message or by the output callback.
                thread::park();
            }
        })?;
        Ok(Self { mailer: Mailer::new(sender, thread.thread().clone()), thread: Some(thread) })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.mailer.send(Message::Shutdown);
        if let Some(thread) = self.thread.take()
            // The last owner may be the event sink itself, on the engine thread.
            && thread.thread().id() != thread::current().id()
            && thread.join().is_err()
        {
            log::error!("the audio engine crashed");
        }
    }
}

impl AudioEngine for Engine {
    fn load(&self, entry: EntryId, track: TrackId, position: Duration, play: bool) {
        self.mailer.send(Message::Load { entry, track, position, play });
    }

    fn prepare(&self, next: Option<(EntryId, TrackId)>) {
        self.mailer.send(Message::Prepare(next));
    }

    fn play(&self) {
        self.mailer.send(Message::Play);
    }

    fn pause(&self) {
        self.mailer.send(Message::Pause);
    }

    fn stop(&self) {
        self.mailer.send(Message::Stop);
    }

    fn seek(&self, position: Duration) {
        self.mailer.send(Message::Seek(position));
    }

    fn set_volume(&self, volume: f32) {
        self.mailer.send(Message::SetVolume(volume));
    }

    fn configure(&self, settings: &AudioSettings) {
        self.mailer.send(Message::Configure(settings.clone()));
    }
}
