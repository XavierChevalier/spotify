use std::time::Duration;

/// When playback should stop by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepTimer {
    After(Duration),
    /// When the track being played then ends.
    EndOfTrack,
}

/// A [`SleepTimer`] that was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sleep {
    /// At this monotonic time.
    At(Duration),
    EndOfTrack,
}

/// How long the volume takes to go down before the end.
const FADE: Duration = Duration::from_secs(10);

impl Sleep {
    pub fn start(timer: SleepTimer, now: Duration) -> Self {
        match timer {
            SleepTimer::After(delay) => Self::At(now + delay),
            SleepTimer::EndOfTrack => Self::EndOfTrack,
        }
    }

    /// Share of the volume to keep at `now`. A track that ends by itself needs no fade.
    pub fn gain(self, now: Duration) -> f32 {
        match self {
            Self::At(end) => (end.saturating_sub(now).as_secs_f32() / FADE.as_secs_f32()).min(1.0),
            Self::EndOfTrack => 1.0,
        }
    }
}
