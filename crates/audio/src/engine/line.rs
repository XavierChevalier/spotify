use std::thread::Thread;

use sillon_application::ports::PortResult;

use super::{
    feed::Feed,
    timeline::{Stretch, Timeline},
};
use crate::{
    master::Master,
    mixer::{Mixer, Source},
    outlet::{Inlet, Outlet, ring},
    pcm::{CHANNELS, MIX_RATE, convert_frames},
};

/// Audio kept ready for the device. Settings take that long to be heard, but the engine may be
/// late by half of it, which happens on a phone with its screen off.
const BUFFER_MS: u32 = 300;
/// Refilling starts when less than this is left.
const LOW_WATER_MS: u32 = 150;
/// Frames mixed at a time.
const BLOCK_FRAMES: usize = 1_024;

/// From the mixer to the device: everything that belongs to one opened output stream.
#[derive(Debug)]
pub(super) struct Line {
    pub id: u64,
    pub rate: u32,
    /// The device is asking for samples.
    pub running: bool,
    inlet: Inlet,
    master: Master,
    /// Finished audio that did not fit in the buffer.
    staged: Vec<f32>,
    staged_from: usize,
    /// Output frame of the first of the `mixed` frames.
    origin: u64,
    mixed: u64,
    /// Output frame of the last [`cut`](Self::cut): nothing before it will be heard.
    cut_at: u64,
    /// The end of the last track was pushed out of the master stage.
    sealed: bool,
}

impl Line {
    pub fn new(id: u64, rate: u32, engine: Thread) -> PortResult<(Self, Outlet)> {
        let (inlet, outlet) = ring((rate * BUFFER_MS / 1_000) as usize, rate, engine);
        let line = Self {
            id,
            rate,
            running: false,
            inlet,
            master: Master::new(rate)?,
            staged: Vec::new(),
            staged_from: 0,
            origin: 0,
            mixed: 0,
            cut_at: 0,
            sealed: false,
        };
        Ok((line, outlet))
    }

    /// Output frames taken by the device so far.
    pub fn played(&self) -> u64 {
        self.inlet.taken()
    }

    /// First output frame that is neither played nor dropped yet.
    pub fn next_to_hear(&self) -> u64 {
        self.played().max(self.cut_at)
    }

    pub fn set_volume(&mut self, gain: f32) {
        self.inlet.set_volume(gain);
    }

    /// Fades in or out.
    pub fn set_open(&mut self, open: bool) {
        self.inlet.set_open(open);
    }

    pub fn is_silenced(&self) -> bool {
        self.inlet.is_silenced()
    }

    /// Drops everything not heard yet. Returns the output frame of what comes next.
    pub fn cut(&mut self) -> u64 {
        self.inlet.flush();
        self.staged.clear();
        self.staged_from = 0;
        self.master.reset();
        self.cut_at = self.inlet.written();
        self.origin = self.cut_at;
        self.mixed = 0;
        self.sealed = false;
        self.cut_at
    }

    /// The device has something to take, be it to drop it.
    pub fn has_samples(&self) -> bool {
        self.inlet.written() > self.played() || !self.staged.is_empty()
    }

    /// Everything there was to hear was heard.
    pub fn is_dry(&self) -> bool {
        self.staged.is_empty() && self.next_to_hear() == self.inlet.written()
    }

    /// Mixes until the buffer is full or the mixer has nothing more to give.
    pub fn fill(&mut self, mixer: &mut Mixer<Feed>, timeline: &mut Timeline) {
        let mut block = [0.0; BLOCK_FRAMES * CHANNELS];
        loop {
            self.push_staged();
            if !self.staged.is_empty() {
                return;
            }
            let rendered = mixer.render(&mut block);
            if let Some(offset) = rendered.joined_at
                && let Some(current) = mixer.current()
            {
                timeline.append(Stretch {
                    feed: current.id,
                    entry: current.entry,
                    track: current.track.clone(),
                    start: self.output_frame(offset),
                    from: 0,
                });
            }
            self.master.process(&block[..rendered.frames * CHANNELS], &mut self.staged);
            if rendered.frames > 0 {
                self.mixed += rendered.frames as u64;
                self.sealed = false;
            }

            if rendered.frames < BLOCK_FRAMES {
                if self.is_time_to_seal(mixer) {
                    self.master.finish(&mut self.staged);
                    self.origin = self.output_frame(0);
                    self.mixed = 0;
                    self.sealed = true;
                }
                self.push_staged();
                return;
            }
        }
    }

    /// Whether to push out the few frames the master stage holds back. It has to be done for the
    /// end of the last track to be heard, but as late as possible: a track that follows in the
    /// meantime is joined better without it.
    fn is_time_to_seal(&self, mixer: &Mixer<Feed>) -> bool {
        let over = mixer.current().is_some_and(Source::is_over);
        let hurry = self.inlet.written() - self.played() <= self.low_water();
        !self.sealed && over && hurry
    }

    /// Asks to be woken up when `frame` is played, or earlier if the buffer needs a refill.
    /// `None`: not at all.
    pub fn wake_at(&mut self, frame: Option<u64>) {
        let written = self.inlet.written();
        let refill = if self.sealed { written } else { written.saturating_sub(self.low_water()) };
        self.inlet.wake_at(frame.map_or(u64::MAX, |frame| frame.min(refill)));
    }

    fn low_water(&self) -> u64 {
        u64::from(self.rate * LOW_WATER_MS / 1_000)
    }

    /// Output frame of the frame mixed `offset` frames from now.
    fn output_frame(&self, offset: usize) -> u64 {
        self.origin + convert_frames(self.mixed + offset as u64, MIX_RATE, self.rate)
    }

    fn push_staged(&mut self) {
        let frames = self.inlet.write(&self.staged[self.staged_from..]);
        self.staged_from += frames * CHANNELS;
        if self.staged_from == self.staged.len() {
            self.staged.clear();
            self.staged_from = 0;
        }
    }
}
