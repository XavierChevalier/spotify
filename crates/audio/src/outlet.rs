//! The ring buffer between the engine thread and the output callback.
//!
//! Volume, play/pause fades and flushes are applied on the callback side: they are heard at once,
//! whatever is waiting in the buffer.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    thread::Thread,
};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::{dsp::Ramp, pcm::CHANNELS};

/// State shared by both sides. Positions count frames since the buffer was created.
#[derive(Debug, Default)]
struct Shared {
    /// Frames taken out of the buffer, whether played or dropped. Written by the callback.
    taken: AtomicU64,
    /// Frames before this one are outdated. Written by the engine.
    flushed: AtomicU64,
    /// The engine wants to be woken up once this many frames are taken.
    wake_at: AtomicU64,
    /// Incremented at each play and each pause: odd means playing.
    gate: AtomicU32,
    /// Last closed gate for which the fade-out is complete. Written by the callback.
    silenced: AtomicU32,
    /// Linear gain, as the bits of an `f32`.
    volume: AtomicU32,
}

/// Creates both ends of a buffer. `engine` is the thread to wake up when it has to act.
pub(crate) fn ring(capacity_frames: usize, rate: u32, engine: Thread) -> (Inlet, Outlet) {
    let (producer, consumer) = RingBuffer::new(capacity_frames * CHANNELS);
    let shared = Arc::new(Shared::default());
    shared.volume.store(1.0_f32.to_bits(), Ordering::Relaxed);
    let inlet = Inlet { ring: producer, shared: Arc::clone(&shared), written: 0 };
    let outlet = Outlet {
        ring: consumer,
        shared,
        gain: Ramp::new(0.0, rate),
        taken: 0,
        silenced: 0,
        engine,
    };
    (inlet, outlet)
}

/// Engine side.
#[derive(Debug)]
pub(crate) struct Inlet {
    ring: Producer<f32>,
    shared: Arc<Shared>,
    written: u64,
}

impl Inlet {
    /// Writes as many whole frames as fit and returns how many.
    pub fn write(&mut self, samples: &[f32]) -> usize {
        let frames = (samples.len() / CHANNELS).min(self.ring.slots() / CHANNELS);
        let (written, _) = self.ring.push_partial_slice(&samples[..frames * CHANNELS]);
        debug_assert_eq!(written.len(), frames * CHANNELS);
        self.written += frames as u64;
        frames
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn taken(&self) -> u64 {
        self.shared.taken.load(Ordering::Acquire)
    }

    /// Everything written so far will not be heard, except for a short fade-out.
    pub fn flush(&mut self) {
        self.shared.flushed.store(self.written, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        self.shared.gate.load(Ordering::Relaxed) % 2 == 1
    }

    /// Fades the sound in or out.
    pub fn set_open(&mut self, open: bool) {
        if self.is_open() != open {
            self.shared.gate.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// The gate is closed and the fade-out is over: the device can stop.
    pub fn is_silenced(&self) -> bool {
        let gate = self.shared.gate.load(Ordering::Relaxed);
        gate.is_multiple_of(2) && self.shared.silenced.load(Ordering::Acquire) == gate
    }

    pub fn set_volume(&mut self, gain: f32) {
        self.shared.volume.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn wake_at(&mut self, taken: u64) {
        self.shared.wake_at.store(taken, Ordering::Release);
    }
}

/// Callback side: the only part of the crate that runs on the real-time thread of the device.
#[derive(Debug)]
pub struct Outlet {
    ring: Consumer<f32>,
    shared: Arc<Shared>,
    gain: Ramp,
    taken: u64,
    silenced: u32,
    engine: Thread,
}

impl Outlet {
    /// Fills `out` with interleaved stereo, silence included.
    ///
    /// Safe to call from a real-time thread: it reads atomics, copies out of a wait-free ring
    /// buffer whose memory was allocated in advance, and multiplies. The only system call is
    /// waking the engine up (a futex on Linux and Android), which never waits, a few times a
    /// second.
    pub fn fill(&mut self, out: &mut [f32]) {
        let gate = self.shared.gate.load(Ordering::Acquire);
        let flushed = self.shared.flushed.load(Ordering::Acquire);
        let volume = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        let open = gate % 2 == 1;

        let mut rest = &mut *out;
        while !rest.is_empty() {
            let outdated = flushed.saturating_sub(self.taken);
            let audible = open && outdated == 0;
            self.gain.set_target(if audible { volume } else { 0.0 });
            let muted = !audible && self.gain.is_settled();
            if muted && outdated == 0 {
                break;
            }
            let mut frames = self.ring.slots() / CHANNELS;
            if outdated > 0 {
                frames = frames.min(usize::try_from(outdated).unwrap_or(usize::MAX));
            }
            if !audible && !muted {
                frames = frames.min(self.gain.frames_to_target());
            }
            if !muted {
                frames = frames.min(rest.len() / CHANNELS);
            }
            if frames == 0 {
                break;
            }
            let Ok(chunk) = self.ring.read_chunk(frames * CHANNELS) else { break };
            if !muted {
                let (now, later) = rest.split_at_mut(frames * CHANNELS);
                let (first, second) = chunk.as_slices();
                now[..first.len()].copy_from_slice(first);
                now[first.len()..].copy_from_slice(second);
                self.gain.apply(now);
                rest = later;
            }
            chunk.commit_all();
            self.taken += frames as u64;
        }
        if !rest.is_empty() {
            rest.fill(0.0);
            // Whatever comes next starts from silence.
            self.gain.jump_to(0.0);
        }

        self.shared.taken.store(self.taken, Ordering::Release);
        let just_silenced = !open && self.silenced != gate && self.gain.is_settled();
        if just_silenced {
            self.silenced = gate;
            self.shared.silenced.store(gate, Ordering::Release);
        }
        if just_silenced || self.taken >= self.shared.wake_at.load(Ordering::Acquire) {
            self.engine.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const RATE: u32 = 1_000; // A fade lasts 20 frames.

    fn open_ring(capacity: usize) -> (Inlet, Outlet) {
        let (mut inlet, outlet) = ring(capacity, RATE, std::thread::current());
        inlet.set_open(true);
        inlet.wake_at(u64::MAX);
        (inlet, outlet)
    }

    fn pull(outlet: &mut Outlet, frames: usize) -> Vec<f32> {
        let mut out = vec![9.0; frames * 2];
        outlet.fill(&mut out);
        crate::test_support::left(&out)
    }

    fn level(value: f32, frames: usize) -> Vec<f32> {
        vec![value; frames * 2]
    }

    fn is_smooth(samples: &[f32]) -> bool {
        samples.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.0501)
    }

    #[test]
    fn samples_come_out_in_order_after_the_fade_in() {
        let (mut inlet, mut outlet) = open_ring(100);
        inlet.write(&level(1.0, 20));
        assert!(is_smooth(&pull(&mut outlet, 20)));
        let ramp: Vec<f32> = (0..160).map(|i| i as f32 / 160.0).collect();
        for part in ramp.chunks(60) {
            assert_eq!(inlet.write(part), part.len() / 2);
            let mut out = vec![0.0; part.len()];
            outlet.fill(&mut out);
            assert_eq!(out, part);
        }
        assert_eq!(inlet.taken(), 100);
    }

    #[test]
    fn a_full_buffer_takes_only_what_fits() {
        let (mut inlet, mut outlet) = open_ring(10);
        assert_eq!(inlet.write(&level(1.0, 15)), 10);
        pull(&mut outlet, 4);
        assert_eq!(inlet.write(&level(1.0, 15)), 4);
        assert_eq!(inlet.written(), 14);
    }

    #[test]
    fn running_dry_gives_silence_and_does_not_count_as_heard() {
        let (mut inlet, mut outlet) = open_ring(100);
        inlet.write(&level(1.0, 30));
        let out = pull(&mut outlet, 50);
        assert!(out[29] > 0.9);
        assert!(out[30..].iter().all(|sample| *sample == 0.0));
        assert_eq!(inlet.taken(), 30);
        inlet.write(&level(1.0, 30));
        assert!(pull(&mut outlet, 10)[0] <= 0.0501, "comes back with a fade");
    }

    #[test]
    fn closing_fades_out_then_holds_the_rest_for_later() {
        let (mut inlet, mut outlet) = open_ring(200);
        inlet.write(&level(1.0, 200));
        pull(&mut outlet, 50);
        inlet.set_open(false);
        assert!(!inlet.is_silenced());
        let out = pull(&mut outlet, 50);
        assert!(is_smooth(&out) && out[0] < 1.0 && out[20..].iter().all(|sample| *sample == 0.0));
        assert!(inlet.is_silenced());
        assert_eq!(inlet.taken(), 70);
        inlet.set_open(true);
        assert!(!inlet.is_silenced());
        let out = pull(&mut outlet, 50);
        assert!(is_smooth(&out) && out[49] == 1.0);
    }

    #[test]
    fn reopening_during_the_fade_out_goes_back_up_smoothly() {
        let (mut inlet, mut outlet) = open_ring(200);
        inlet.write(&level(1.0, 200));
        pull(&mut outlet, 50);
        inlet.set_open(false);
        let mut heard = pull(&mut outlet, 10);
        inlet.set_open(true);
        heard.extend(pull(&mut outlet, 40));
        assert!(is_smooth(&heard));
        assert_eq!(heard.last(), Some(&1.0));
        assert!(!inlet.is_silenced());
    }

    #[test]
    fn a_flush_skips_to_what_is_written_after_it() {
        let (mut inlet, mut outlet) = open_ring(300);
        inlet.write(&level(1.0, 200));
        pull(&mut outlet, 50);
        inlet.flush();
        inlet.write(&level(-0.5, 100));
        let out = pull(&mut outlet, 60);
        assert!(is_smooth(&out), "{out:?}");
        assert!(out[..19].iter().all(|sample| *sample > 0.0));
        assert!(out[20..40].iter().all(|sample| *sample <= 0.0));
        assert_eq!(out[59], -0.5);
        assert_eq!(inlet.taken(), 200 + 40);
    }

    #[test]
    fn a_flush_while_paused_drops_everything_silently_on_resume() {
        let (mut inlet, mut outlet) = open_ring(100);
        inlet.write(&level(1.0, 100));
        pull(&mut outlet, 10);
        inlet.set_open(false);
        pull(&mut outlet, 30);
        inlet.flush();
        inlet.set_open(true);
        assert!(pull(&mut outlet, 10).iter().all(|sample| *sample == 0.0));
        assert_eq!(inlet.taken(), 100);
        assert_eq!(inlet.write(&level(0.5, 200)), 100);
    }

    #[test]
    fn volume_changes_are_smooth_and_time_goes_on_when_muted() {
        let (mut inlet, mut outlet) = open_ring(200);
        inlet.write(&level(1.0, 200));
        let mut heard = pull(&mut outlet, 30);
        inlet.set_volume(0.0);
        heard.extend(pull(&mut outlet, 50));
        inlet.set_volume(0.5);
        heard.extend(pull(&mut outlet, 50));
        assert!(is_smooth(&heard));
        assert_eq!((heard[79], heard[129]), (0.0, 0.5));
        assert_eq!(inlet.taken(), 130);
    }

    #[test]
    fn the_engine_is_woken_up_when_asked_and_not_before() {
        // `park_timeout(0)` consumes a pending wake-up without waiting; there is no way to see
        // whether there was one but to hand the outlet a thread that waits for it.
        let (told, wakes) = std::sync::mpsc::channel();
        let engine = std::thread::spawn(move || {
            std::thread::park();
            told.send(()).unwrap();
        });
        let (mut inlet, mut outlet) = ring(100, RATE, engine.thread().clone());
        inlet.set_open(true);
        inlet.write(&level(1.0, 100));
        inlet.wake_at(50);
        pull(&mut outlet, 49);
        assert!(wakes.recv_timeout(Duration::from_millis(100)).is_err());
        pull(&mut outlet, 1);
        wakes.recv_timeout(Duration::from_secs(20)).unwrap();
        engine.join().unwrap();
    }
}
