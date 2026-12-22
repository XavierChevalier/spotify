use std::time::Duration;

use sillon_domain::{RepeatMode, TrackId};

use crate::ports::RemoteState;

/// How far apart two positions can be and still be the same, given the time an answer takes.
const TOLERANCE: Duration = Duration::from_secs(2);

/// What matters when comparing two states of a device. By default, nothing is active.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Gist {
    pub active: bool,
    /// `None`: not known.
    pub track: Option<TrackId>,
    pub playing: bool,
    pub shuffled: bool,
    pub repeat: RepeatMode,
    /// `None`: not known.
    pub volume: Option<u8>,
    pub position: Duration,
    pub as_of: Duration,
}

impl Gist {
    pub fn of(state: Option<&RemoteState>, now: Duration) -> Self {
        state.map_or_else(Self::default, |state| Self {
            active: true,
            track: state.track.as_ref().map(|track| track.id.clone()),
            playing: state.playing,
            shuffled: state.shuffle,
            repeat: state.repeat,
            volume: state.device.volume,
            position: state.position,
            as_of: now,
        })
    }

    /// Whether both describe the same thing, given the time between them.
    pub fn matches(&self, other: &Self) -> bool {
        if !(self.active && other.active) {
            return self.active == other.active;
        }
        let now = self.as_of.max(other.as_of);
        same_if_known(self.track.as_ref(), other.track.as_ref())
            && same_if_known(self.volume, other.volume)
            && (self.playing, self.shuffled, self.repeat)
                == (other.playing, other.shuffled, other.repeat)
            && self.position_at(now).abs_diff(other.position_at(now)) <= TOLERANCE
    }

    fn position_at(&self, now: Duration) -> Duration {
        let elapsed = if self.playing { now.saturating_sub(self.as_of) } else { Duration::ZERO };
        self.position + elapsed
    }
}

fn same_if_known<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
    one.zip(other).is_none_or(|(one, other)| one == other)
}
