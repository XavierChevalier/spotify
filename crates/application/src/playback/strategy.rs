use std::{sync::Arc, time::Duration};

use sillon_domain::{EntryId, PlayContext, QueueEntry, RepeatMode, Track};

use super::{core::Cx, queue::TrackedQueue};
use crate::{Capabilities, Notice, Output, PlaybackStatus};

/// One way of producing sound. Commands show their effect at once in [`queue`](Self::queue) and
/// [`playhead`](Self::playhead); what really happens comes later and corrects them.
pub(super) trait Strategy {
    // --- Commands --------------------------------------------------------------------------

    fn play(&mut self, selection: Selection, cx: &mut Cx<'_>);
    fn resume(&mut self, cx: &mut Cx<'_>);
    fn pause(&mut self, cx: &mut Cx<'_>);
    fn next(&mut self, cx: &mut Cx<'_>);
    /// Plays the previous track, or the same one from its start when it is the first.
    fn go_back(&mut self, cx: &mut Cx<'_>);
    /// `position` is within the current track.
    fn seek(&mut self, position: Duration, cx: &mut Cx<'_>);
    fn set_shuffled(&mut self, on: bool, seed: u64, cx: &mut Cx<'_>);
    fn set_repeat(&mut self, repeat: RepeatMode, cx: &mut Cx<'_>);
    fn set_volume(&mut self, percent: u8, cx: &mut Cx<'_>);
    /// `tracks` are playable.
    fn enqueue(&mut self, tracks: Vec<Arc<Track>>, place: Place, cx: &mut Cx<'_>);
    fn edit(&mut self, edit: QueueEdit, cx: &mut Cx<'_>);

    // --- Life cycle ------------------------------------------------------------------------

    /// Continues what another strategy was playing.
    fn take_over(&mut self, session: Session, cx: &mut Cx<'_>);
    /// Goes silent and gives away what it was playing.
    fn hand_over(&mut self, cx: &mut Cx<'_>) -> Session;

    // --- Reading ---------------------------------------------------------------------------

    fn queue(&self) -> &TrackedQueue;
    fn playhead(&self) -> Playhead;
    fn upcoming(&self) -> Upcoming;
    fn output(&self) -> Output;
    fn volume(&self) -> Option<u8>;
    fn capabilities(&self) -> Capabilities;
}

/// What the user chose to listen to.
#[derive(Debug)]
pub(super) struct Selection {
    pub context: PlayContext,
    pub tracks: Vec<Arc<Track>>,
    pub start: Option<usize>,
    /// `None` keeps the current mode.
    pub shuffled: Option<bool>,
    pub seed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Right after the current track.
    Next,
    /// After the other tracks added by hand.
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QueueEdit {
    Remove(EntryId),
    Move { entry: EntryId, to: usize },
    JumpTo(EntryId),
    ClearManual,
}

/// Playback on its way from a strategy to another, or from the last run to this one.
#[derive(Debug, Default)]
pub(super) struct Session {
    pub queue: TrackedQueue,
    pub position: Duration,
    pub playing: bool,
}

/// `position` was measured at the monotonic time `as_of`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Playhead {
    pub status: PlaybackStatus,
    pub position: Duration,
    pub as_of: Duration,
}

impl Playhead {
    pub fn position_at(&self, now: Duration) -> Duration {
        match self.status {
            PlaybackStatus::Playing => self.position + now.saturating_sub(self.as_of),
            _ => self.position,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Upcoming {
    pub entries: Arc<[QueueEntry]>,
    pub manual_len: usize,
}

pub(super) fn unavailable(track: &Track) -> Notice {
    Notice::TrackUnavailable { title: Arc::clone(&track.title) }
}
