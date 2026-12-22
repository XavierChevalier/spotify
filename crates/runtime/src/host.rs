use std::sync::Arc;

use sillon_application::{library::Pages, ports::Clock};
use sillon_presentation::Host;
use sillon_session::AudioCache;

use crate::ArtworkCache;

pub(crate) const MEGABYTE: u64 = 1 << 20;

/// What the settings act on.
pub(crate) struct Machine {
    pub utc_offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
    pub clock: Arc<dyn Clock>,
    pub audio: Arc<AudioCache>,
    pub artwork: Arc<ArtworkCache>,
    pub pages: Arc<Pages>,
}

impl Host for Machine {
    fn local_hour(&self) -> u8 {
        local_hour(self.clock.unix_ms() / 1_000, (self.utc_offset_seconds)())
    }

    fn set_cache_limit(&self, megabytes: u32) {
        if let Err(error) = self.audio.set_limit(u64::from(megabytes) * MEGABYTE) {
            log::warn!("the size of the audio cache did not change: {error}");
        }
    }

    fn clear_caches(&self) {
        self.pages.clear();
        self.artwork.clear();
        if let Err(error) = self.audio.clear() {
            log::warn!("the audio cache was not emptied: {error}");
        }
    }
}

fn local_hour(unix_seconds: u64, offset: i32) -> u8 {
    let seconds = i64::try_from(unix_seconds).unwrap_or(0) + i64::from(offset);
    // Always within 0..24.
    u8::try_from(seconds.div_euclid(3_600).rem_euclid(24)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hour_is_the_one_on_the_wall() {
        let half_past_ten_at_night = 22 * 3_600 + 1_800;
        assert_eq!(local_hour(half_past_ten_at_night, 0), 22);
        assert_eq!(local_hour(half_past_ten_at_night, 2 * 3_600), 0);
        assert_eq!(local_hour(1_800, -3_600), 23);
        assert_eq!(local_hour(half_past_ten_at_night, 5 * 3_600 + 1_800), 4);
    }
}
