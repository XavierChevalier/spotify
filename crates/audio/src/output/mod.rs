//! Where the sound goes.

#[cfg(feature = "device")]
mod cpal;
#[cfg(any(test, feature = "testing"))]
mod memory;

use sillon_application::ports::PortResult;

#[cfg(feature = "device")]
pub use self::cpal::CpalOutput;
#[cfg(any(test, feature = "testing"))]
pub use self::memory::MemoryOutput;
use crate::outlet::Outlet;

/// Called when the stream died and has to be opened again. May come from any thread.
pub type LostSignal = Box<dyn Fn() + Send>;

/// A stereo output. Used from the engine thread only.
pub trait OutputDevice: Send {
    /// Rate the current default device works at.
    fn sample_rate(&mut self) -> PortResult<u32>;

    /// Opens the current default device in place of any earlier one, without starting it. The
    /// device calls [`Outlet::fill`] whenever it needs samples.
    fn open(&mut self, sample_rate: u32, outlet: Outlet, lost: LostSignal) -> PortResult<()>;

    fn start(&mut self) -> PortResult<()>;

    /// Stops asking for samples and lets the hardware sleep. [`start`](Self::start) resumes.
    fn stop(&mut self);
}
