use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::Duration,
};

use sillon_application::ports::{AudioQuality, PortError, PortResult, TrackStreams};
use sillon_domain::{EntryId, TrackId};

use crate::{
    mixer::Source,
    pcm::{CHANNELS, MIX_RATE, frames_in},
    reader::{Block, TrackReader},
};

/// Decoded audio wanted ahead of the mixer: it hides hiccups of the network.
const RESERVE_FRAMES: usize = 4 * MIX_RATE as usize;
/// First block after opening or seeking: short, to be heard soon.
const FIRST_BLOCK_FRAMES: usize = MIX_RATE as usize / 2;
const BLOCK_FRAMES: usize = MIX_RATE as usize;

/// A queue entry being played: the audio decoded ahead, and what it takes to get more.
///
/// Reading may block on the network, so it is done elsewhere: [`take_errand`](Self::take_errand)
/// gives the reader away to a worker, [`receive`](Self::receive) takes it back with a block.
#[derive(Debug)]
pub(super) struct Feed {
    pub entry: EntryId,
    pub track: TrackId,
    pub id: FeedId,
    /// Errands hold the other end: they give up when nobody waits for them any more.
    presence: Arc<()>,
    reader: Option<Box<TrackReader>>,
    errand_running: bool,
    /// Where to go before reading more.
    seek: Option<Duration>,
    blocks: VecDeque<Vec<f32>>,
    /// Samples already read from the first block.
    cursor: usize,
    queued_frames: usize,
    /// Next frame given to the mixer.
    position: u64,
    length: Option<u64>,
    normalization_db: Option<f32>,
    /// The end of the track is in `blocks`.
    complete: bool,
    failure: Option<PortError>,
}

/// Tells feeds apart, even when they play the same entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FeedId(pub u64);

/// Something slow to do for a feed.
pub(super) struct Errand {
    task: Task,
    seek: Option<Duration>,
    block_frames: usize,
    presence: Weak<()>,
}

enum Task {
    Open(TrackId),
    Read(Box<TrackReader>),
}

/// What an errand brings back.
#[derive(Debug)]
pub(super) struct Supply {
    reader: Box<TrackReader>,
    /// Only when the track was just opened.
    normalization_db: Option<f32>,
    block: Block,
}

impl Errand {
    /// Does the work. `None` when the feed is gone: the user has moved on.
    pub fn run(
        self,
        streams: &dyn TrackStreams,
        quality: AudioQuality,
    ) -> Option<PortResult<Supply>> {
        let is_wanted = || self.presence.strong_count() > 0;
        if !is_wanted() {
            return None;
        }
        let (mut reader, opened) = match self.task {
            Task::Read(reader) => (reader, None),
            Task::Open(track) => {
                let stream = match streams.open(&track, quality) {
                    Ok(stream) => stream,
                    Err(error) => return Some(Err(error)),
                };
                if !is_wanted() {
                    return None;
                }
                let normalization_db = stream.normalization_gain_db;
                match TrackReader::open(stream) {
                    Ok(reader) => (Box::new(reader), Some(normalization_db)),
                    Err(error) => return Some(Err(error)),
                }
            }
        };
        let mut read = || {
            // A track that was just opened already is at its start.
            if let Some(position) = self.seek
                && (opened.is_none() || !position.is_zero())
            {
                reader.seek(position)?;
            }
            reader.read(self.block_frames)
        };
        Some(read().map(|block| Supply { reader, normalization_db: opened.flatten(), block }))
    }
}

impl Feed {
    pub fn new(id: FeedId, entry: EntryId, track: TrackId, position: Duration) -> Self {
        Self {
            entry,
            track,
            id,
            presence: Arc::new(()),
            reader: None,
            errand_running: false,
            seek: Some(position),
            blocks: VecDeque::new(),
            cursor: 0,
            queued_frames: 0,
            position: frames_in(position, MIX_RATE),
            length: None,
            normalization_db: None,
            complete: false,
            failure: None,
        }
    }

    pub fn is(&self, entry: EntryId, track: &TrackId) -> bool {
        self.entry == entry && self.track == *track
    }

    /// Next frame given to the mixer.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Why no more audio will come, once everything read before the failure was played.
    pub fn failure(&self) -> Option<&PortError> {
        self.failure.as_ref().filter(|_| self.queued_frames == 0)
    }

    pub fn seek(&mut self, position: Duration) {
        let frame = frames_in(position, MIX_RATE);
        self.position = self.length.map_or(frame, |length| frame.min(length));
        self.seek = Some(position);
        self.drop_blocks();
    }

    /// What has to be done to keep the mixer supplied, if anything.
    pub fn take_errand(&mut self) -> Option<Errand> {
        let wanted = self.seek.is_some() || (!self.complete && self.queued_frames < RESERVE_FRAMES);
        if self.errand_running || self.failure.is_some() || !wanted {
            return None;
        }
        self.errand_running = true;
        let seek = self.seek.take();
        Some(Errand {
            task: match self.reader.take() {
                Some(reader) => Task::Read(reader),
                None => Task::Open(self.track.clone()),
            },
            block_frames: if seek.is_some() { FIRST_BLOCK_FRAMES } else { BLOCK_FRAMES },
            seek,
            presence: Arc::downgrade(&self.presence),
        })
    }

    pub fn receive(&mut self, supply: PortResult<Supply>) {
        self.errand_running = false;
        let Supply { reader, normalization_db, block } = match supply {
            Ok(supply) => supply,
            Err(error) => {
                self.failure = Some(error);
                return;
            }
        };
        self.length = reader.total_frames();
        self.normalization_db = self.normalization_db.or(normalization_db);
        self.reader = Some(reader);
        if self.seek.is_some() {
            return; // Moved in the meantime: this block is not wanted any more.
        }
        self.complete = block.last;
        self.queued_frames += block.samples.len() / CHANNELS;
        self.blocks.push_back(block.samples);
    }

    fn drop_blocks(&mut self) {
        self.blocks.clear();
        self.cursor = 0;
        self.queued_frames = 0;
        self.complete = false;
    }
}

impl Source for Feed {
    fn available(&self) -> usize {
        self.queued_frames
    }

    fn read(&mut self, out: &mut [f32]) {
        let mut filled = 0;
        while let Some(block) = self.blocks.front()
            && filled < out.len()
        {
            let len = (block.len() - self.cursor).min(out.len() - filled);
            out[filled..filled + len].copy_from_slice(&block[self.cursor..self.cursor + len]);
            filled += len;
            self.cursor += len;
            if self.cursor == block.len() {
                self.blocks.pop_front();
                self.cursor = 0;
            }
        }
        self.queued_frames -= filled / CHANNELS;
        self.position += (filled / CHANNELS) as u64;
    }

    fn is_over(&self) -> bool {
        self.complete && self.queued_frames == 0
    }

    fn is_cut_short(&self) -> bool {
        self.failure().is_some()
    }

    fn remaining(&self) -> Option<u64> {
        if self.complete {
            // The length told by the file may be an estimate; this is not.
            return Some(self.queued_frames as u64);
        }
        Some(self.length?.saturating_sub(self.position))
    }

    fn length(&self) -> Option<u64> {
        self.length
    }

    fn normalization_db(&self) -> Option<f32> {
        self.normalization_db
    }
}
