//! The play queue: what plays now, what follows, and why.
//!
//! Two lists feed playback. The *context* is what the user started (an album, a playlist…) in its
//! play order, shuffled or not. The *manual queue* holds what they added by hand; it always plays
//! first and survives a change of context.

use std::{collections::VecDeque, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{PlayContext, RepeatMode, Track, TrackId};

/// Identifies one occurrence of a track in the queue (the same track can be there twice).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntryId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: EntryId,
    pub track: Arc<Track>,
    /// Added by hand, as opposed to coming from the context.
    pub manual: bool,
}

/// Why playback moves on: repeating one track only applies when it ends by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    TrackEnded,
    UserRequest,
}

/// Serializable form of a [`PlayQueue`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    context: Option<PlayContext>,
    entries: Vec<QueueEntry>,
    order: Vec<usize>,
    cursor: Option<usize>,
    manual: VecDeque<QueueEntry>,
    current: Option<QueueEntry>,
    repeat: RepeatMode,
    shuffled: bool,
    next_id: u64,
}

/// Invariants, checked by [`PlayQueue::restore`]:
/// - `order` is a permutation of the indices of `entries`;
/// - `cursor`, when set, is an index into `order`;
/// - every entry is playable and has a unique id below `next_id`.
#[derive(Clone, Debug)]
pub struct PlayQueue(QueueSnapshot);

impl Default for PlayQueue {
    fn default() -> Self {
        Self(QueueSnapshot {
            context: None,
            entries: Vec::new(),
            order: Vec::new(),
            cursor: None,
            manual: VecDeque::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffled: false,
            next_id: 0,
        })
    }
}

impl PlayQueue {
    pub fn new() -> Self {
        Self::default()
    }

    // --- Reading ---------------------------------------------------------------------------

    pub const fn current(&self) -> Option<&QueueEntry> {
        self.0.current.as_ref()
    }

    pub const fn context(&self) -> Option<&PlayContext> {
        self.0.context.as_ref()
    }

    pub const fn repeat(&self) -> RepeatMode {
        self.0.repeat
    }

    pub const fn is_shuffled(&self) -> bool {
        self.0.shuffled
    }

    /// Everything that will play after the current entry, manual entries first.
    pub fn upcoming(&self) -> impl Iterator<Item = &QueueEntry> {
        self.0.manual.iter().chain(self.upcoming_context())
    }

    pub fn manual_len(&self) -> usize {
        self.0.manual.len()
    }

    /// What plays when the current track ends by itself.
    pub fn peek_next(&self) -> Option<&QueueEntry> {
        if self.0.repeat == RepeatMode::One && self.0.current.is_some() {
            return self.0.current.as_ref();
        }
        self.upcoming().next().or_else(|| {
            let wraps = self.0.repeat != RepeatMode::Off;
            wraps.then(|| self.entry_at(0)).flatten()
        })
    }

    // --- Starting --------------------------------------------------------------------------

    /// Starts a context at `start` (an index into `tracks`; `None`: wherever the play order
    /// begins). Tracks that cannot be played are left out; starting on one starts on the next
    /// playable one. The manual queue is kept. Returns the entry to play.
    pub fn play(
        &mut self,
        context: PlayContext,
        tracks: impl IntoIterator<Item = Arc<Track>>,
        start: Option<usize>,
        seed: u64,
    ) -> Option<&QueueEntry> {
        let mut entries = Vec::new();
        let mut first = None;
        for (index, track) in tracks.into_iter().enumerate() {
            if !track.playable {
                continue;
            }
            if first.is_none() && start.is_some_and(|start| index >= start) {
                first = Some(entries.len());
            }
            entries.push(self.new_entry(track, false));
        }
        self.0.context = Some(context);
        self.0.order = (0..entries.len()).collect();
        self.0.entries = entries;
        if self.0.shuffled {
            self.shuffle_order(first, seed);
            first = None;
        }
        self.0.cursor = (!self.0.order.is_empty()).then(|| first.unwrap_or(0));
        self.0.current = self.0.cursor.and_then(|cursor| self.entry_at(cursor)).cloned();
        self.current()
    }

    /// Adds tracks after the end of the context (autoplay, radio).
    pub fn extend(&mut self, tracks: impl IntoIterator<Item = Arc<Track>>) {
        for track in tracks {
            if track.playable {
                let entry = self.new_entry(track, false);
                self.0.order.push(self.0.entries.len());
                self.0.entries.push(entry);
            }
        }
    }

    // --- Moving ----------------------------------------------------------------------------

    /// Moves on and returns what to play, or `None` at the end (the current entry then stays).
    pub fn advance(&mut self, reason: SkipReason) -> Option<&QueueEntry> {
        let repeat_one = self.0.repeat == RepeatMode::One && reason == SkipReason::TrackEnded;
        if repeat_one && self.0.current.is_some() {
            return self.current();
        }
        if let Some(entry) = self.0.manual.pop_front() {
            self.0.current = Some(entry);
            return self.current();
        }
        let next = self.0.cursor.map_or(0, |cursor| cursor + 1);
        if next < self.0.order.len() {
            self.go_to(next)
        } else if self.0.repeat != RepeatMode::Off && !self.0.order.is_empty() {
            self.go_to(0)
        } else {
            None
        }
    }

    /// Goes back in the context. From a manual entry, returns to the context entry it
    /// interrupted. At the very beginning, stays there unless the context repeats.
    pub fn go_back(&mut self) -> Option<&QueueEntry> {
        let Some(cursor) = self.0.cursor else { return self.current() };
        let on_manual_entry = self.0.current.as_ref().is_some_and(|entry| entry.manual);
        let target = match cursor {
            cursor if on_manual_entry => cursor,
            0 if self.0.repeat == RepeatMode::Off => 0,
            0 => self.0.order.len() - 1,
            cursor => cursor - 1,
        };
        self.go_to(target)
    }

    /// Plays an upcoming entry now. Manual entries placed before it are dropped if it is manual
    /// itself, and kept otherwise.
    pub fn jump_to(&mut self, id: EntryId) -> Option<&QueueEntry> {
        if let Some(index) = self.0.manual.iter().position(|entry| entry.id == id) {
            self.0.current = self.0.manual.drain(..=index).next_back();
            return self.current();
        }
        let position = self.context_position(id)?;
        self.go_to(position)
    }

    // --- Editing ---------------------------------------------------------------------------

    /// Adds a track at the end of the manual queue. `None` when it cannot be played.
    pub fn enqueue(&mut self, track: Arc<Track>) -> Option<EntryId> {
        let entry = self.new_playable_entry(track)?;
        let id = entry.id;
        self.0.manual.push_back(entry);
        Some(id)
    }

    /// Adds a track right after the current one. `None` when it cannot be played.
    pub fn enqueue_next(&mut self, track: Arc<Track>) -> Option<EntryId> {
        let entry = self.new_playable_entry(track)?;
        let id = entry.id;
        self.0.manual.push_front(entry);
        Some(id)
    }

    /// Removes an upcoming entry. The current entry and past ones cannot be removed.
    pub fn remove(&mut self, id: EntryId) -> bool {
        if let Some(index) = self.0.manual.iter().position(|entry| entry.id == id) {
            self.0.manual.remove(index);
            return true;
        }
        let Some(position) = self.upcoming_context_position(id) else { return false };
        let index = self.0.order.remove(position);
        self.0.entries.remove(index);
        for other in &mut self.0.order {
            if *other > index {
                *other -= 1;
            }
        }
        true
    }

    /// Moves an upcoming entry to index `to` of [`upcoming`](Self::upcoming).
    ///
    /// Manual entries stay together at the front: a context entry dropped among them becomes
    /// manual, and a manual entry dropped further down stops at the end of the manual queue.
    pub fn move_entry(&mut self, id: EntryId, to: usize) -> bool {
        if let Some(from) = self.0.manual.iter().position(|entry| entry.id == id) {
            if let Some(entry) = self.0.manual.remove(from) {
                self.0.manual.insert(to.min(self.0.manual.len()), entry);
            }
            return true;
        }
        let Some(from) = self.upcoming_context_position(id) else { return false };
        if to < self.0.manual.len() {
            let Some(mut entry) = self.entry_at(from).cloned() else { return false };
            self.remove(id);
            entry.manual = true;
            self.0.manual.insert(to, entry);
        } else {
            let index = self.0.order.remove(from);
            let first = self.first_upcoming();
            let target = (first + to - self.0.manual.len()).min(self.0.order.len());
            self.0.order.insert(target, index);
        }
        true
    }

    pub fn clear_manual(&mut self) {
        self.0.manual.clear();
    }

    // --- Modes -----------------------------------------------------------------------------

    pub const fn set_repeat(&mut self, repeat: RepeatMode) {
        self.0.repeat = repeat;
    }

    /// Shuffling keeps the current context entry and reorders everything else after it. Turning
    /// shuffle off goes back to the natural order, continuing from the current entry.
    pub fn set_shuffled(&mut self, shuffled: bool, seed: u64) {
        if self.0.shuffled == shuffled {
            return;
        }
        self.0.shuffled = shuffled;
        let current = self.0.cursor.and_then(|cursor| self.0.order.get(cursor)).copied();
        if shuffled {
            self.shuffle_order(current, seed);
            self.0.cursor = current.map(|_| 0);
        } else {
            self.0.order.sort_unstable();
            self.0.cursor = current;
        }
    }

    // --- Persistence -----------------------------------------------------------------------

    pub fn snapshot(&self) -> QueueSnapshot {
        self.0.clone()
    }

    /// Rebuilds a queue, or `None` when the snapshot breaks an invariant (corrupted storage).
    pub fn restore(snapshot: QueueSnapshot) -> Option<Self> {
        let mut seen = vec![false; snapshot.entries.len()];
        for &index in &snapshot.order {
            if std::mem::replace(seen.get_mut(index)?, true) {
                return None;
            }
        }
        let mut ids: Vec<EntryId> =
            snapshot.entries.iter().chain(&snapshot.manual).map(|entry| entry.id).collect();
        ids.sort_unstable();
        let all = || snapshot.entries.iter().chain(&snapshot.manual).chain(&snapshot.current);
        let valid = snapshot.order.len() == snapshot.entries.len()
            && snapshot.cursor.is_none_or(|cursor| cursor < snapshot.order.len())
            && ids.windows(2).all(|pair| pair[0] != pair[1])
            && all().all(|entry| entry.track.playable && entry.id.0 < snapshot.next_id);
        valid.then_some(Self(snapshot))
    }

    // --- Internals -------------------------------------------------------------------------

    fn new_entry(&mut self, track: Arc<Track>, manual: bool) -> QueueEntry {
        let id = EntryId(self.0.next_id);
        self.0.next_id += 1;
        QueueEntry { id, track, manual }
    }

    fn new_playable_entry(&mut self, track: Arc<Track>) -> Option<QueueEntry> {
        track.playable.then(|| self.new_entry(track, true))
    }

    fn entry_at(&self, position: usize) -> Option<&QueueEntry> {
        self.0.entries.get(*self.0.order.get(position)?)
    }

    fn go_to(&mut self, position: usize) -> Option<&QueueEntry> {
        let entry = self.entry_at(position)?.clone();
        self.0.cursor = Some(position);
        self.0.current = Some(entry);
        self.current()
    }

    fn first_upcoming(&self) -> usize {
        self.0.cursor.map_or(0, |cursor| cursor + 1)
    }

    fn upcoming_context(&self) -> impl Iterator<Item = &QueueEntry> {
        self.0
            .order
            .get(self.first_upcoming()..)
            .unwrap_or_default()
            .iter()
            .filter_map(|&index| self.0.entries.get(index))
    }

    fn context_position(&self, id: EntryId) -> Option<usize> {
        self.0.order.iter().position(|&index| self.0.entries[index].id == id)
    }

    fn upcoming_context_position(&self, id: EntryId) -> Option<usize> {
        self.context_position(id).filter(|&position| position >= self.first_upcoming())
    }

    /// Shuffles `order`, with the entry of index `first` in front when given.
    fn shuffle_order(&mut self, first: Option<usize>, seed: u64) {
        let mut random = SplitMix64(seed);
        self.0.order.sort_unstable();
        if let Some(first) = first {
            self.0.order.remove(first);
        }
        for i in (1..self.0.order.len()).rev() {
            let j = random.below(i + 1);
            self.0.order.swap(i, j);
        }
        if let Some(first) = first {
            self.0.order.insert(0, first);
        }
        self.spread_artists();
    }

    /// True randomness clusters: where the same artist would play twice in a row, swaps in the
    /// next track by somebody else.
    fn spread_artists(&mut self) {
        let entries = &self.0.entries;
        let order = &mut self.0.order;
        let artist = |index: usize| entries[index].track.artists.first().map(|artist| &artist.id);
        for i in 1..order.len() {
            let previous = artist(order[i - 1]);
            if artist(order[i]) == previous
                && let Some(offset) = order[i + 1..]
                    .iter()
                    .take(SPREAD_WINDOW)
                    .position(|&index| artist(index) != previous)
            {
                order.swap(i, i + 1 + offset);
            }
        }
    }
}

/// How far ahead to look for another artist. Bounds the cost on libraries by a single artist.
const SPREAD_WINDOW: usize = 64;

/// Small, fast, deterministic generator. Good enough for shuffling, not for secrets.
struct SplitMix64(u64);

impl SplitMix64 {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..bound` (multiply-shift; the bias is below 2⁻³² for any real queue).
    const fn below(&mut self, bound: usize) -> usize {
        ((self.next() as u128 * bound as u128) >> 64) as usize
    }
}

impl QueueSnapshot {
    /// Tracks of the context in their natural order.
    pub fn context_track_ids(&self) -> impl Iterator<Item = &TrackId> {
        self.entries.iter().map(|entry| &entry.track.id)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::{AlbumRef, ArtistRef, Artwork};

    fn track_by(id: &str, artist: &str) -> Arc<Track> {
        Arc::new(Track {
            id: id.into(),
            title: id.into(),
            artists: vec![ArtistRef { id: artist.into(), name: artist.into() }],
            album: AlbumRef { id: "al".into(), title: "Al".into(), artwork: Artwork::default() },
            duration: Duration::from_mins(3),
            disc: 1,
            number: 1,
            explicit: false,
            playable: true,
        })
    }

    fn track(id: &str) -> Arc<Track> {
        track_by(id, id)
    }

    fn unplayable(id: &str) -> Arc<Track> {
        Arc::new(Track { playable: false, ..(*track(id)).clone() })
    }

    /// A queue playing `ids` (space-separated) from `start`.
    fn playing(ids: &str, start: usize) -> PlayQueue {
        let mut queue = PlayQueue::new();
        queue.play(PlayContext::Tracks, ids.split(' ').map(track), Some(start), 0);
        queue
    }

    fn current(queue: &PlayQueue) -> &str {
        queue.current().map_or("-", |entry| entry.track.id.as_str())
    }

    fn upcoming(queue: &PlayQueue) -> String {
        let ids: Vec<_> = queue.upcoming().map(|entry| entry.track.id.as_str()).collect();
        ids.join(" ")
    }

    fn entry(queue: &PlayQueue, track: &str) -> EntryId {
        queue.upcoming().find(|entry| entry.track.id.as_str() == track).expect("in queue").id
    }

    mod starting {
        use super::*;

        #[test]
        fn plays_from_the_chosen_track() {
            let queue = playing("a b c d", 1);
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("b", "c d"));
        }

        #[test]
        fn leaves_out_unplayable_tracks_and_starts_on_the_next_playable_one() {
            let mut queue = PlayQueue::new();
            let tracks = [track("a"), unplayable("b"), track("c"), unplayable("d"), track("e")];
            queue.play(PlayContext::Tracks, tracks, Some(1), 0);
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("c", "e"));
        }

        #[test]
        fn an_empty_context_plays_nothing() {
            let mut queue = PlayQueue::new();
            assert_eq!(queue.play(PlayContext::Tracks, [unplayable("a")], Some(0), 0), None);
            assert_eq!(queue.advance(SkipReason::UserRequest), None);
            assert_eq!(queue.go_back(), None);
        }

        #[test]
        fn keeps_the_manual_queue_when_the_context_changes() {
            let mut queue = playing("a b", 0);
            queue.enqueue(track("x"));
            queue.play(PlayContext::LikedTracks, [track("c"), track("d")], Some(0), 0);
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("c", "x d"));
            assert_eq!(queue.context(), Some(&PlayContext::LikedTracks));
        }

        #[test]
        fn shuffled_playback_starts_with_the_chosen_track() {
            let mut queue = PlayQueue::new();
            queue.set_shuffled(true, 0);
            for seed in 0..20 {
                queue.play(PlayContext::Tracks, "a b c d e".split(' ').map(track), Some(3), seed);
                assert_eq!(current(&queue), "d");
                assert_eq!(queue.upcoming().count(), 4);
            }
        }
    }

    mod moving {
        use super::*;

        #[test]
        fn plays_manual_entries_before_the_rest_of_the_context() {
            let mut queue = playing("a b", 0);
            queue.enqueue(track("x"));
            queue.enqueue(track("y"));
            queue.enqueue_next(track("w"));
            assert_eq!(upcoming(&queue), "w x y b");
            let mut played = vec![];
            while let Some(entry) = queue.advance(SkipReason::TrackEnded) {
                played.push(entry.track.id.to_string());
            }
            assert_eq!(played, ["w", "x", "y", "b"]);
            assert_eq!(current(&queue), "b", "the last track stays current at the end");
        }

        #[test]
        fn repeat_one_only_applies_when_the_track_ends_by_itself() {
            let mut queue = playing("a b", 0);
            queue.set_repeat(RepeatMode::One);
            assert_eq!(queue.peek_next().unwrap().track.id.as_str(), "a");
            queue.advance(SkipReason::TrackEnded);
            assert_eq!(current(&queue), "a");
            queue.advance(SkipReason::UserRequest);
            assert_eq!(current(&queue), "b");
        }

        #[test]
        fn repeat_all_wraps_in_both_directions() {
            let mut queue = playing("a b c", 2);
            queue.set_repeat(RepeatMode::All);
            assert_eq!(queue.peek_next().unwrap().track.id.as_str(), "a");
            queue.advance(SkipReason::TrackEnded);
            assert_eq!(current(&queue), "a");
            queue.go_back();
            assert_eq!(current(&queue), "c");
        }

        #[test]
        fn going_back_stops_at_the_first_track() {
            let mut queue = playing("a b", 1);
            queue.go_back();
            assert_eq!(current(&queue), "a");
            queue.go_back();
            assert_eq!(current(&queue), "a");
        }

        #[test]
        fn going_back_from_a_manual_entry_returns_to_the_interrupted_track() {
            let mut queue = playing("a b", 0);
            queue.enqueue(track("x"));
            queue.advance(SkipReason::UserRequest);
            assert_eq!(current(&queue), "x");
            queue.go_back();
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("a", "b"));
        }

        #[test]
        fn jumping_to_a_manual_entry_drops_those_before_it() {
            let mut queue = playing("a b", 0);
            for id in ["x", "y", "z"] {
                queue.enqueue(track(id));
            }
            queue.jump_to(entry(&queue, "y"));
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("y", "z b"));
        }

        #[test]
        fn jumping_in_the_context_keeps_the_manual_queue() {
            let mut queue = playing("a b c d", 0);
            queue.enqueue(track("x"));
            queue.jump_to(entry(&queue, "c"));
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("c", "x d"));
            assert_eq!(queue.jump_to(EntryId(999)), None);
            assert_eq!(current(&queue), "c", "an unknown entry changes nothing");
        }

        #[test]
        fn a_queue_without_context_plays_manual_entries() {
            let mut queue = PlayQueue::new();
            queue.enqueue(track("x"));
            assert_eq!(queue.peek_next().unwrap().track.id.as_str(), "x");
            queue.advance(SkipReason::UserRequest);
            assert_eq!(current(&queue), "x");
            assert_eq!(queue.peek_next(), None);
        }

        #[test]
        fn extending_continues_after_the_last_track() {
            let mut queue = playing("a", 0);
            assert_eq!(queue.peek_next(), None);
            queue.extend([track("r1"), unplayable("r2"), track("r3")]);
            assert_eq!(upcoming(&queue), "r1 r3");
        }
    }

    mod editing {
        use super::*;

        #[test]
        fn removes_upcoming_entries_only() {
            let mut queue = playing("a b c d", 1);
            queue.enqueue(track("x"));
            let playing_now = queue.current().unwrap().id;
            assert!(!queue.remove(playing_now));
            assert!(queue.remove(entry(&queue, "x")));
            assert!(queue.remove(entry(&queue, "c")));
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("b", "d"));
        }

        #[test]
        fn removing_while_shuffled_keeps_the_natural_order_intact() {
            let mut queue = playing("a b c d e", 0);
            queue.set_shuffled(true, 7);
            queue.remove(entry(&queue, "c"));
            queue.set_shuffled(false, 0);
            assert_eq!(upcoming(&queue), "b d e");
        }

        #[test]
        fn reorders_within_each_part() {
            let mut queue = playing("a b c d", 0);
            queue.enqueue(track("x"));
            queue.enqueue(track("y"));
            queue.move_entry(entry(&queue, "y"), 0);
            assert_eq!(upcoming(&queue), "y x b c d");
            queue.move_entry(entry(&queue, "d"), 2);
            assert_eq!(upcoming(&queue), "y x d b c");
            queue.move_entry(entry(&queue, "d"), 99);
            assert_eq!(upcoming(&queue), "y x b c d");
        }

        #[test]
        fn a_context_entry_dropped_among_manual_ones_becomes_manual() {
            let mut queue = playing("a b c", 0);
            queue.enqueue(track("x"));
            queue.enqueue(track("y"));
            queue.move_entry(entry(&queue, "c"), 1);
            assert_eq!(upcoming(&queue), "x c y b");
            assert_eq!(queue.manual_len(), 3);
        }

        #[test]
        fn a_manual_entry_dropped_in_the_context_stops_at_the_boundary() {
            let mut queue = playing("a b c", 0);
            queue.enqueue(track("x"));
            queue.enqueue(track("y"));
            queue.move_entry(entry(&queue, "x"), 3);
            assert_eq!(upcoming(&queue), "y x b c");
        }

        #[test]
        fn refuses_unplayable_tracks() {
            let mut queue = playing("a", 0);
            assert_eq!(queue.enqueue(unplayable("x")), None);
            assert_eq!(queue.enqueue_next(unplayable("x")), None);
            assert_eq!(upcoming(&queue), "");
        }
    }

    mod shuffling {
        use super::*;

        #[test]
        fn turning_shuffle_off_continues_from_the_current_track() {
            let mut queue = playing("a b c d e", 0);
            queue.set_shuffled(true, 3);
            queue.jump_to(entry(&queue, "c"));
            queue.set_shuffled(false, 0);
            assert_eq!((current(&queue), upcoming(&queue).as_str()), ("c", "d e"));
        }

        #[test]
        fn the_same_seed_gives_the_same_order() {
            let shuffled = |seed| {
                let mut queue = playing("a b c d e f g h i j", 0);
                queue.set_shuffled(true, seed);
                upcoming(&queue)
            };
            assert_eq!(shuffled(1), shuffled(1));
            assert_ne!(shuffled(1), shuffled(2));
        }

        #[test]
        fn every_position_is_reachable() {
            let mut queue = playing("a b c d", 0);
            let mut second = std::collections::BTreeSet::new();
            for seed in 0..64 {
                queue.set_shuffled(true, seed);
                second.insert(queue.upcoming().next().unwrap().track.id.to_string());
                queue.set_shuffled(false, 0);
            }
            assert_eq!(second.into_iter().collect::<String>(), "bcd");
        }

        #[test]
        fn avoids_playing_an_artist_twice_in_a_row() {
            let tracks = (0..30).map(|i| track_by(&i.to_string(), ["ana", "bo", "cy"][i % 3]));
            let mut queue = PlayQueue::new();
            queue.set_shuffled(true, 0);
            queue.play(PlayContext::Tracks, tracks, None, 11);
            let artists: Vec<_> =
                queue.upcoming().map(|entry| entry.track.artists[0].id.clone()).collect();
            let repeats = artists.windows(2).filter(|pair| pair[0] == pair[1]).count();
            assert!(repeats <= 2, "{repeats} repeats in {artists:?}");
        }
    }

    mod persistence {
        use super::*;

        #[test]
        fn survives_a_round_trip() {
            let mut queue = playing("a b c d", 1);
            queue.enqueue(track("x"));
            queue.set_shuffled(true, 5);
            queue.set_repeat(RepeatMode::All);
            let json = serde_json::to_string(&queue.snapshot()).unwrap();
            let restored = PlayQueue::restore(serde_json::from_str(&json).unwrap()).unwrap();
            assert_eq!(restored.snapshot(), queue.snapshot());
        }

        #[test]
        fn rejects_corrupted_snapshots() {
            type Corruption = fn(&mut QueueSnapshot);
            let corruptions: [(&str, Corruption); 6] = [
                ("index out of range", |s| s.order[0] = 9),
                ("duplicate index", |s| s.order[0] = s.order[1]),
                ("missing index", |s| s.order.truncate(1)),
                ("cursor out of range", |s| s.cursor = Some(3)),
                ("reused id", |s| s.next_id = 0),
                ("duplicate id", |s| s.entries[0].id = s.entries[1].id),
            ];
            for (name, corrupt) in corruptions {
                let mut snapshot = playing("a b c", 0).snapshot();
                corrupt(&mut snapshot);
                assert!(PlayQueue::restore(snapshot).is_none(), "{name}");
            }
        }
    }

    #[derive(Clone, Debug)]
    enum Op {
        Play { len: usize, start: usize, seed: u64 },
        Advance(bool),
        Back,
        Enqueue(bool),
        Remove(usize),
        Move(usize, usize),
        Jump(usize),
        Shuffle(bool, u64),
        Repeat(u8),
        Extend(usize),
    }

    fn any_op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0usize..8, 0usize..8, any::<u64>()).prop_map(|(len, start, seed)| Op::Play {
                len,
                start,
                seed
            }),
            any::<bool>().prop_map(Op::Advance),
            Just(Op::Back),
            any::<bool>().prop_map(Op::Enqueue),
            (0usize..12).prop_map(Op::Remove),
            (0usize..12, 0usize..12).prop_map(|(from, to)| Op::Move(from, to)),
            (0usize..12).prop_map(Op::Jump),
            (any::<bool>(), any::<u64>()).prop_map(|(on, seed)| Op::Shuffle(on, seed)),
            (0u8..3).prop_map(Op::Repeat),
            (0usize..4).prop_map(Op::Extend),
        ]
    }

    fn apply(queue: &mut PlayQueue, op: &Op) {
        let nth = |queue: &PlayQueue, n: usize| queue.upcoming().nth(n).map(|entry| entry.id);
        match *op {
            Op::Play { len, start, seed } => {
                let tracks = (0..len).map(|i| track(&format!("t{i}")));
                queue.play(PlayContext::Tracks, tracks, Some(start), seed);
            }
            Op::Advance(ended) => {
                let reason = if ended { SkipReason::TrackEnded } else { SkipReason::UserRequest };
                queue.advance(reason);
            }
            Op::Back => _ = queue.go_back(),
            Op::Enqueue(true) => _ = queue.enqueue(track("m")),
            Op::Enqueue(false) => _ = queue.enqueue_next(track("m")),
            Op::Remove(n) => _ = nth(queue, n).map(|id| queue.remove(id)),
            Op::Move(n, to) => _ = nth(queue, n).map(|id| queue.move_entry(id, to)),
            Op::Jump(n) => _ = nth(queue, n).and_then(|id| queue.jump_to(id).map(|_| ())),
            Op::Shuffle(on, seed) => queue.set_shuffled(on, seed),
            Op::Repeat(n) => queue
                .set_repeat([RepeatMode::Off, RepeatMode::All, RepeatMode::One][usize::from(n)]),
            Op::Extend(n) => queue.extend((0..n).map(|i| track(&format!("e{i}")))),
        }
    }

    proptest! {
        #[test]
        fn invariants_hold_after_any_sequence_of_operations(
            ops in prop::collection::vec(any_op(), 0..40)
        ) {
            let mut queue = PlayQueue::new();
            for op in &ops {
                apply(&mut queue, op);
                prop_assert!(PlayQueue::restore(queue.snapshot()).is_some(), "after {:?}", op);
            }
        }

        #[test]
        fn what_was_announced_is_what_plays(ops in prop::collection::vec(any_op(), 0..40)) {
            let mut queue = PlayQueue::new();
            for op in &ops {
                apply(&mut queue, op);
            }
            let announced = queue.peek_next().map(|entry| entry.id);
            let played = queue.advance(SkipReason::TrackEnded).map(|entry| entry.id);
            prop_assert_eq!(announced, played);
        }

        #[test]
        fn shuffling_loses_and_duplicates_nothing(len in 1usize..60, start in 0usize..60, seed: u64) {
            let mut queue = PlayQueue::new();
            let tracks = (0..len).map(|i| track(&i.to_string()));
            queue.play(PlayContext::Tracks, tracks, Some(start % len), 0);
            queue.set_shuffled(true, seed);
            let mut ids: Vec<_> = queue.current().into_iter().chain(queue.upcoming()).map(|e| e.id).collect();
            ids.sort_unstable();
            ids.dedup();
            prop_assert_eq!(ids.len(), len);
        }
    }
}
