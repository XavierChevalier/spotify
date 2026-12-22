use std::{collections::VecDeque, time::Duration};

use sillon_domain::{EntryId, TrackId};

use super::feed::FeedId;
use crate::pcm::{MIX_RATE, convert_frames, duration_of};

/// Which track each frame sent to the output belongs to.
///
/// The mixer works ahead of the ears by the length of the ring buffer. This is what turns the
/// number of frames actually played into an entry and a position.
#[derive(Debug, Default)]
pub(super) struct Timeline {
    stretches: VecDeque<Stretch>,
}

/// Consecutive output frames of one track.
#[derive(Clone, Debug)]
pub(super) struct Stretch {
    pub feed: FeedId,
    pub entry: EntryId,
    pub track: TrackId,
    /// Output frame at which it starts.
    pub start: u64,
    /// Frame of the track, at [`MIX_RATE`], heard at `start`.
    pub from: u64,
}

impl Stretch {
    /// Frame of the track heard at an output frame.
    pub fn frame_at(&self, output_frame: u64, output_rate: u32) -> u64 {
        let elapsed = output_frame.saturating_sub(self.start);
        self.from + convert_frames(elapsed, output_rate, MIX_RATE)
    }

    pub fn position_at(&self, output_frame: u64, output_rate: u32) -> Duration {
        duration_of(self.frame_at(output_frame, output_rate), MIX_RATE)
    }
}

impl Timeline {
    pub fn clear(&mut self) {
        self.stretches.clear();
    }

    /// Everything before was flushed: only `stretch` will be heard.
    pub fn restart(&mut self, stretch: Stretch) {
        self.stretches.clear();
        self.stretches.push_back(stretch);
    }

    pub fn append(&mut self, stretch: Stretch) {
        self.stretches.push_back(stretch);
    }

    /// The stretch being heard.
    pub fn heard(&self) -> Option<&Stretch> {
        self.stretches.front()
    }

    /// Output frame at which another track starts to be heard.
    pub fn next_start(&self) -> Option<u64> {
        self.stretches.get(1).map(|next| next.start)
    }

    /// Moves to the next stretch if its first frame was played. Returns whether it did.
    pub fn advance(&mut self, played: u64) -> bool {
        let due = self.next_start().is_some_and(|start| played > start);
        if due {
            self.stretches.pop_front();
        }
        due
    }
}
