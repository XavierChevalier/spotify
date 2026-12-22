use std::{sync::Arc, time::Duration};

use sillon_domain::{
    Device, EntryId, PlayContext, PlayQueue, QueueEntry, SkipReason, Track, TrackId,
};

use super::{
    super::{
        queue::TrackedQueue,
        strategy::{Playhead, Upcoming},
    },
    gist::Gist,
};
use crate::{PlaybackStatus, ports::PlayRequest};

/// What the device is doing, as far as Sillon knows. Cheap to copy.
#[derive(Clone, Debug, Default)]
pub(super) struct Belief {
    pub queue: TrackedQueue,
    /// What the device says comes next, when it is not what `queue` says: only the device knows
    /// how it shuffles, or what it adds at the end of a context.
    told: Option<Arc<[QueueEntry]>>,
    pub device: Option<Device>,
    /// The device was told to play `queue`. Otherwise the queue waits here for the user to press
    /// play.
    pub live: bool,
    pub motion: Motion,
    position: Duration,
    as_of: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Motion {
    #[default]
    Paused,
    /// Asked to play something, not confirmed yet.
    Starting,
    Playing,
}

/// Names what only the device knows. Counts down from the top, far from the ids of a queue.
#[derive(Debug, Default)]
pub(super) struct ForeignIds(u64);

impl ForeignIds {
    const fn next(&mut self) -> EntryId {
        let id = EntryId(u64::MAX - self.0);
        self.0 += 1;
        id
    }
}

impl Belief {
    /// A session that no device knows about yet.
    pub fn waiting(queue: TrackedQueue, position: Duration, now: Duration) -> Self {
        Self { queue, position, as_of: now, ..Self::default() }
    }

    pub fn wants_play(&self) -> bool {
        self.motion != Motion::Paused
    }

    pub fn playhead(&self) -> Playhead {
        let status = match self.motion {
            _ if self.queue.current().is_none() => PlaybackStatus::Idle,
            Motion::Paused => PlaybackStatus::Paused,
            Motion::Starting => PlaybackStatus::Buffering,
            Motion::Playing => PlaybackStatus::Playing,
        };
        Playhead { status, position: self.position, as_of: self.as_of }
    }

    pub const fn place(&mut self, position: Duration, now: Duration) {
        self.position = position;
        self.as_of = now;
    }

    /// Changes the motion without moving the playhead.
    pub fn set_motion(&mut self, motion: Motion, now: Duration) {
        self.place(self.playhead().position_at(now), now);
        self.motion = motion;
    }

    /// The device confirms that it does what it was asked.
    pub fn arrive(&mut self, now: Duration) {
        if self.motion == Motion::Starting {
            self.set_motion(Motion::Playing, now);
        }
    }

    pub fn upcoming(&self) -> Upcoming {
        match &self.told {
            Some(entries) => Upcoming { entries: Arc::clone(entries), manual_len: 0 },
            None => {
                Upcoming { entries: self.queue.following(), manual_len: self.queue.manual_len() }
            }
        }
    }

    /// What the device should say if it is asked.
    pub fn gist(&self) -> Gist {
        if !self.live {
            return Gist::default();
        }
        Gist {
            active: true,
            track: self.queue.current_track().cloned(),
            playing: self.wants_play(),
            shuffled: self.queue.is_shuffled(),
            repeat: self.queue.repeat(),
            volume: self.device.as_ref().and_then(|device| device.volume),
            position: self.position,
            as_of: self.as_of,
        }
    }

    /// Goes to what should come next.
    pub fn skip(&mut self) {
        let Some(told) = self.told.take() else {
            self.queue.travel(|queue| queue.advance(SkipReason::UserRequest));
            return;
        };
        let Some((next, rest)) = told.split_first() else { return };
        if !self.align(&next.track.id) {
            let context = self.queue.context().cloned();
            self.adopt(context, Track::clone(&next.track), &[]);
        }
        self.told = Some(rest.into());
    }

    pub fn go_back(&mut self) {
        self.told = None;
        self.queue.travel(PlayQueue::go_back);
    }

    /// Forgets the order told by the device, which is about to change.
    pub fn forget_order(&mut self) {
        self.told = None;
    }

    /// Moves the queue to `track`, before or after the current one. `false` when it is not there.
    pub fn align(&mut self, track: &TrackId) -> bool {
        if self.queue.current_track() == Some(track) {
            return true;
        }
        let ahead = self.queue.upcoming().find(|entry| entry.track.id == *track);
        if let Some(entry) = ahead.map(|entry| entry.id) {
            return self.queue.travel(|queue| queue.jump_to(entry));
        }
        let mut earlier = PlayQueue::clone(&self.queue);
        for _ in 0..self.queue.snapshot().context_track_ids().count() {
            if earlier.go_back().is_some_and(|entry| entry.track.id == *track) {
                return self.queue.travel(|queue| {
                    *queue = earlier;
                    queue.current()
                });
            }
        }
        false
    }

    /// Replaces the queue by what the device plays on its own.
    pub fn adopt(&mut self, context: Option<PlayContext>, track: Track, following: &[Track]) {
        self.told = None;
        // It is being played, whatever the catalog says.
        let track = Track { playable: true, ..track };
        let tracks = std::iter::once(&track).chain(following).cloned().map(Arc::new);
        let queue = self.queue.edit();
        queue.clear_manual();
        queue.play(context.unwrap_or(PlayContext::Tracks), tracks, Some(0), 0);
    }

    /// Takes note of what the device will play next. It only tells the first tracks: when they
    /// are those of the queue, the queue knows better.
    pub fn listen(&mut self, tracks: Vec<Track>, ids: &mut ForeignIds) {
        let same = |entry: &QueueEntry, track: &Track| entry.track.id == track.id;
        let agrees = if tracks.is_empty() {
            self.queue.upcoming().next().is_none()
        } else {
            self.queue.upcoming().count() >= tracks.len()
                && self.queue.upcoming().zip(&tracks).all(|(entry, track)| same(entry, track))
        };
        if agrees {
            self.told = None;
            return;
        }
        let unchanged = self.told.as_ref().is_some_and(|told| {
            told.len() == tracks.len()
                && told.iter().zip(&tracks).all(|(entry, track)| same(entry, track))
        });
        if !unchanged {
            let entry =
                |track| QueueEntry { id: ids.next(), track: Arc::new(track), manual: false };
            self.told = Some(tracks.into_iter().map(entry).collect());
        }
    }

    /// How to make a device play this. `None` when there is nothing.
    pub fn request(&self) -> Option<PlayRequest> {
        let context = self.queue.context().cloned().unwrap_or(PlayContext::Tracks);
        let Some(current) = self.queue.current_track() else {
            context.uri()?;
            return Some(PlayRequest {
                context,
                tracks: Vec::new(),
                start: None,
                position: Duration::ZERO,
            });
        };
        let tracks: Vec<_> = self.queue.snapshot().context_track_ids().cloned().collect();
        let start = Some(current.clone());
        if tracks.contains(current) {
            return Some(PlayRequest { context, tracks, start, position: self.position });
        }
        // Added by hand: no context can start with it, but a plain list can.
        let following = self.queue.upcoming().map(|entry| &entry.track.id);
        let tracks = std::iter::once(current).chain(following).cloned().collect();
        let context = PlayContext::Tracks;
        Some(PlayRequest { context, tracks, start, position: self.position })
    }
}
