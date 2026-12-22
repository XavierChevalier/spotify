use std::{sync::Arc, time::Duration};

use parking_lot::{Condvar, Mutex};
use sillon_application::ports::{PortError, PortResult};

use super::{LostSignal, OutputDevice};
use crate::{outlet::Outlet, pcm::CHANNELS};

/// A sound card made of memory: the test decides when it asks for samples, and gets them.
///
/// Clones share the same card, so a test keeps one and gives the other to the engine.
#[derive(Clone)]
pub struct MemoryOutput(Arc<(Mutex<Card>, Condvar)>);

struct Card {
    sample_rate: u32,
    stream: Option<(Outlet, LostSignal)>,
    running: bool,
    present: bool,
    opened: usize,
}

impl std::fmt::Debug for MemoryOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let card = self.0.0.lock();
        f.debug_struct("MemoryOutput")
            .field("sample_rate", &card.sample_rate)
            .field("running", &card.running)
            .finish_non_exhaustive()
    }
}

impl MemoryOutput {
    pub fn new(sample_rate: u32) -> Self {
        let card = Card { sample_rate, stream: None, running: false, present: true, opened: 0 };
        Self(Arc::new((Mutex::new(card), Condvar::new())))
    }

    /// Plays `frames` frames and returns what was heard. Silence while the device is stopped.
    pub fn pull(&self, frames: usize) -> Vec<f32> {
        let mut card = self.0.0.lock();
        let mut out = vec![0.0; frames * CHANNELS];
        if card.running
            && let Some((outlet, _)) = &mut card.stream
        {
            outlet.fill(&mut out);
        }
        out
    }

    pub fn is_running(&self) -> bool {
        self.0.0.lock().running
    }

    /// Blocks until the engine starts (`true`) or stops (`false`) the device. Returns `false`
    /// when that did not happen within `patience`: the test should fail, not hang.
    #[must_use]
    pub fn wait_until_running(&self, running: bool, patience: Duration) -> bool {
        let (card, changed) = &*self.0;
        let waiting = |card: &mut Card| card.running != running;
        !changed.wait_while_for(&mut card.lock(), waiting, patience).timed_out()
    }

    /// How many times a stream was opened.
    pub fn opened(&self) -> usize {
        self.0.0.lock().opened
    }

    /// Breaks the current stream, as when another device becomes the default one.
    pub fn switch_device(&self, sample_rate: u32) {
        let mut card = self.0.0.lock();
        card.sample_rate = sample_rate;
        card.running = false;
        if let Some((_, lost)) = card.stream.take() {
            lost();
        }
    }

    /// Without a device, nothing can be opened any more.
    pub fn set_present(&self, present: bool) {
        self.0.0.lock().present = present;
    }
}

impl OutputDevice for MemoryOutput {
    fn sample_rate(&mut self) -> PortResult<u32> {
        let card = self.0.0.lock();
        if card.present { Ok(card.sample_rate) } else { Err(PortError::NoActiveDevice) }
    }

    fn open(&mut self, sample_rate: u32, outlet: Outlet, lost: LostSignal) -> PortResult<()> {
        let mut card = self.0.0.lock();
        if !card.present || sample_rate != card.sample_rate {
            return Err(PortError::NoActiveDevice);
        }
        card.stream = Some((outlet, lost));
        card.running = false;
        card.opened += 1;
        Ok(())
    }

    fn start(&mut self) -> PortResult<()> {
        let (card, changed) = &*self.0;
        let mut card = card.lock();
        if card.stream.is_none() {
            return Err(PortError::NoActiveDevice);
        }
        card.running = true;
        changed.notify_all();
        Ok(())
    }

    fn stop(&mut self) {
        let (card, changed) = &*self.0;
        card.lock().running = false;
        changed.notify_all();
    }
}
