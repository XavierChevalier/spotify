use std::{
    sync::LazyLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sillon_application::ports::{Clock, Entropy};

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The clocks of the system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn monotonic(&self) -> Duration {
        START.elapsed()
    }

    fn unix_ms(&self) -> u64 {
        // A clock set before 1970 reads as zero.
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        elapsed.as_millis().try_into().unwrap_or(u64::MAX)
    }
}

/// The random generator of the operating system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemEntropy;

impl Entropy for SystemEntropy {
    fn fill(&self, bytes: &mut [u8]) {
        if let Err(error) = getrandom::fill(bytes) {
            // Going on would make sign-in secrets predictable. Linux and Android only fail here
            // before the first boot has gathered entropy, which is long before any app runs.
            log::error!("no secure randomness: {error}");
            std::process::abort();
        }
    }
}
