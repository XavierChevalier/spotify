use std::{
    sync::Arc,
    thread::{self, Thread},
    time::Duration,
};

use crossbeam_channel::{Receiver, Sender};
use sillon_application::ports::{
    AudioSettings, EngineEvent, EngineEventSink, JobRunner, PortError, PortResult, TrackStreams,
};
use sillon_domain::{EntryId, TrackId};

use super::{
    feed::{Feed, FeedId, Supply},
    line::Line,
    timeline::{Stretch, Timeline},
};
use crate::{
    mixer::{Mixer, Source},
    output::OutputDevice,
    pcm::{MIX_RATE, frames_in},
};

/// The next track is asked for this long before it is needed: opening it takes a few seconds on
/// a bad network.
const NEXT_LEAD: Duration = Duration::from_secs(20);
/// [`EngineEvent::Position`] events per second.
const POSITIONS_PER_SECOND: u32 = 4;
/// Times in a row a stream may die before playing anything. Then there is no usable output.
const MAX_LOSSES: u8 = 3;

/// What the engine thread reacts to.
#[derive(Debug)]
pub(super) enum Message {
    Load { entry: EntryId, track: TrackId, position: Duration, play: bool },
    Prepare(Option<(EntryId, TrackId)>),
    Play,
    Pause,
    Stop,
    Seek(Duration),
    SetVolume(f32),
    Configure(AudioSettings),
    Supplied(FeedId, PortResult<Supply>),
    OutputLost { line: u64 },
    Shutdown,
}

/// Sends messages to the engine thread and wakes it up.
#[derive(Clone, Debug)]
pub(super) struct Mailer {
    sender: Sender<Message>,
    engine: Thread,
}

impl Mailer {
    pub fn new(sender: Sender<Message>, engine: Thread) -> Self {
        Self { sender, engine }
    }

    pub fn send(&self, message: Message) {
        if self.sender.send(message).is_ok() {
            self.engine.unpark();
        }
    }
}

/// What the outside world gives to the engine.
pub(super) struct Outside {
    pub streams: Arc<dyn TrackStreams>,
    /// Runs what may block on the network.
    pub jobs: Arc<dyn JobRunner>,
    pub device: Box<dyn OutputDevice>,
    pub events: EngineEventSink,
}

/// Everything the engine thread does, one [`step`](Self::step) at a time. It never waits, so
/// tests can run it without threads.
pub(super) struct Core {
    outside: Outside,
    inbox: Receiver<Message>,
    mailer: Mailer,
    settings: AudioSettings,
    gain: f32,
    mixer: Mixer<Feed>,
    timeline: Timeline,
    /// `None` until there is something to play, and after the device was lost.
    line: Option<Line>,
    phase: Phase,
    /// Feed for which [`EngineEvent::NextNeeded`] was sent.
    asked_after: Option<FeedId>,
    last_id: u64,
    losses: u8,
}

/// Where playback is, as heard by the user. Frames are those of the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Paused, or nothing loaded.
    Still,
    /// Should be playing, but nothing after `since` was heard yet.
    Waiting { since: u64, reported: bool },
    /// `reported_at`: when the last position was sent.
    Audible { reported_at: u64 },
}

impl Core {
    /// Must be called on the thread that will run [`step`](Self::step).
    pub fn new(outside: Outside, sender: Sender<Message>, inbox: Receiver<Message>) -> Self {
        let settings = AudioSettings::default();
        Self {
            outside,
            inbox,
            mailer: Mailer::new(sender, thread::current()),
            mixer: Mixer::new(&settings),
            settings,
            gain: 1.0,
            timeline: Timeline::default(),
            line: None,
            phase: Phase::Still,
            asked_after: None,
            last_id: 0,
            losses: 0,
        }
    }

    /// Does everything there is to do now. Returns `false` when the engine has to end.
    pub fn step(&mut self) -> bool {
        loop {
            while let Ok(message) = self.inbox.try_recv() {
                if matches!(message, Message::Shutdown) {
                    return false;
                }
                self.handle(message);
            }
            // Only once every command was read: a track skipped at once is never opened.
            self.send_errands();
            if self.inbox.is_empty() {
                break;
            }
        }
        self.drive_output();
        self.report();
        self.schedule_wake_up();
        true
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Load { entry, track, position, play } => {
                self.load(entry, track, position, play);
            }
            Message::Prepare(next) => self.prepare(next),
            Message::Play => self.play(),
            Message::Pause => self.pause(),
            Message::Stop => self.unload(),
            Message::Seek(position) => self.move_to(position),
            Message::SetVolume(volume) => {
                // Hearing is logarithmic: the cube makes the slider feel even.
                self.gain = volume.clamp(0.0, 1.0).powi(3);
                if let Some(line) = &mut self.line {
                    line.set_volume(self.gain);
                }
            }
            Message::Configure(settings) => {
                self.mixer.configure(&settings);
                self.settings = settings;
            }
            Message::Supplied(id, supply) => {
                if let Some(feed) = self.mixer.sources_mut().find(|feed| feed.id == id) {
                    feed.receive(supply);
                }
            }
            Message::OutputLost { line } => {
                if self.line.as_ref().is_some_and(|current| current.id == line) {
                    self.recover_output();
                }
            }
            Message::Shutdown => {}
        }
    }

    // --- Commands --------------------------------------------------------------------------

    fn load(&mut self, entry: EntryId, track: TrackId, position: Duration, play: bool) {
        // Skipping to the prepared track is instantaneous: it is already open.
        let prepared = self.mixer.take_next().filter(|next| next.is(entry, &track));
        let feed = match prepared {
            Some(mut feed) => {
                if !position.is_zero() {
                    feed.seek(position);
                }
                feed
            }
            None => self.new_feed(entry, track, position),
        };
        self.mixer.play(feed);
        self.restart(play);
    }

    fn prepare(&mut self, next: Option<(EntryId, TrackId)>) {
        let Some(heard) = self.timeline.heard().cloned() else {
            log::debug!("nothing is loaded: ignoring what should follow");
            return;
        };
        let is_wanted =
            |feed: &Feed| next.as_ref().is_some_and(|(entry, track)| feed.is(*entry, track));
        if let Some(current) = self.mixer.current()
            && current.id != heard.feed
        {
            // What was declared before is already on its way to the speaker.
            if is_wanted(current) {
                return;
            }
            self.move_to(heard.position_at(self.played(), self.output_rate()));
        }
        if self.mixer.next().is_some_and(is_wanted) {
            return;
        }
        let feed = next.map(|(entry, track)| self.new_feed(entry, track, Duration::ZERO));
        self.mixer.set_next(feed);
    }

    fn play(&mut self) {
        if self.is_playing() || self.mixer.current().is_none() {
            return;
        }
        let since = self.line.as_ref().map_or(0, Line::next_to_hear);
        self.phase = Phase::Waiting { since, reported: false };
        if let Some(line) = &mut self.line {
            line.set_open(true);
        }
    }

    fn pause(&mut self) {
        if !self.is_playing() {
            return;
        }
        self.phase = Phase::Still;
        if let Some(line) = &mut self.line {
            line.set_open(false);
        }
        self.report_paused();
    }

    /// Fades out and forgets every track.
    fn unload(&mut self) {
        self.mixer.clear();
        self.timeline.clear();
        self.phase = Phase::Still;
        if let Some(line) = &mut self.line {
            line.cut();
            line.set_open(false);
        }
    }

    // --- Tracks ----------------------------------------------------------------------------

    fn new_feed(&mut self, entry: EntryId, track: TrackId, position: Duration) -> Feed {
        Feed::new(FeedId(self.new_id()), entry, track, position)
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Moves inside the track being heard.
    fn move_to(&mut self, position: Duration) {
        let Some(heard) = self.timeline.heard().cloned() else { return };
        match self.mixer.current_mut() {
            Some(current) if current.id == heard.feed => {
                current.seek(position);
                self.mixer.cut();
            }
            // The mixer is ahead of the ears, already in the next track. Takes the previous one
            // back; what followed it follows again.
            _ => {
                let previous = self.new_feed(heard.entry, heard.track, position);
                let following = self.mixer.take_current();
                self.mixer.play(previous);
                self.mixer.set_next(following.map(|mut feed| {
                    feed.seek(Duration::ZERO);
                    feed
                }));
            }
        }
        self.restart(self.is_playing());
    }

    /// Drops the audio waiting to be heard and continues with the current feed, from where it is.
    fn restart(&mut self, play: bool) {
        let Some(current) = self.mixer.current() else { return };
        let start = self.line.as_mut().map_or(0, Line::cut);
        self.timeline.restart(Stretch {
            feed: current.id,
            entry: current.entry,
            track: current.track.clone(),
            start,
            from: current.position(),
        });
        if let Some(line) = &mut self.line {
            line.set_open(play);
        }
        if play {
            self.phase = Phase::Waiting { since: start, reported: false };
        } else {
            self.phase = Phase::Still;
            self.report_paused();
        }
    }

    /// Hands out the slow work: opening, seeking and decoding ahead.
    fn send_errands(&mut self) {
        for feed in self.mixer.sources_mut() {
            let Some(errand) = feed.take_errand() else { continue };
            let id = feed.id;
            let quality = self.settings.quality;
            let streams = Arc::clone(&self.outside.streams);
            let mailer = self.mailer.clone();
            self.outside.jobs.run(Box::new(move || {
                if let Some(supply) = errand.run(&*streams, quality) {
                    mailer.send(Message::Supplied(id, supply));
                }
            }));
        }
    }

    // --- Output ----------------------------------------------------------------------------

    fn is_playing(&self) -> bool {
        self.phase != Phase::Still
    }

    fn played(&self) -> u64 {
        self.line.as_ref().map_or(0, Line::played)
    }

    fn output_rate(&self) -> u32 {
        self.line.as_ref().map_or(MIX_RATE, |line| line.rate)
    }

    /// Keeps the buffer full while playing, and the device asleep when there is no use for it.
    fn drive_output(&mut self) {
        if !self.is_playing() {
            if let Some(line) = &mut self.line
                && line.running
                && line.is_silenced()
            {
                self.outside.device.stop();
                line.running = false;
            }
            return;
        }
        if self.line.is_none() && self.mixer.current().is_some_and(|feed| feed.available() > 0) {
            match self.open_line() {
                Ok(line) => self.line = Some(line),
                Err(error) => return self.give_up_output(&error),
            }
        }
        let Some(line) = &mut self.line else { return };
        line.fill(&mut self.mixer, &mut self.timeline);
        if !line.running && line.has_samples() {
            line.running = true;
            if let Err(error) = self.outside.device.start() {
                log::warn!("the audio output does not start: {error}");
                self.mailer.send(Message::OutputLost { line: line.id });
            }
        }
    }

    fn open_line(&mut self) -> PortResult<Line> {
        let id = self.new_id();
        let device = &mut self.outside.device;
        let rate = device.sample_rate()?;
        let (mut line, outlet) = Line::new(id, rate, thread::current())?;
        let mailer = self.mailer.clone();
        let lost = Box::new(move || mailer.send(Message::OutputLost { line: id }));
        device.open(rate, outlet, lost)?;
        line.set_volume(self.gain);
        line.set_open(true);
        Ok(line)
    }

    /// The stream died, with what it had not played: starts again from what was heard. The new
    /// default device is opened when there is something to play on it.
    fn recover_output(&mut self) {
        let played = self.played();
        let heard = self.timeline.heard();
        let position = heard.map(|heard| heard.position_at(played, self.output_rate()));
        self.line = None;
        self.losses = if played > 0 { 0 } else { self.losses + 1 };
        if self.losses > MAX_LOSSES {
            self.give_up_output(&PortError::NoActiveDevice);
        } else if let Some(position) = position {
            self.move_to(position);
        }
    }

    fn give_up_output(&mut self, error: &PortError) {
        log::error!("no usable audio output: {error}");
        self.losses = 0;
        let entry = self.timeline.heard().map(|heard| heard.entry);
        self.unload();
        if let Some(entry) = entry {
            self.emit(EngineEvent::Failed { entry, error: PortError::NoActiveDevice });
        }
    }

    /// Asks the output callback for a wake-up when something will have to be done.
    fn schedule_wake_up(&mut self) {
        let Some(line) = &mut self.line else { return };
        let next = match self.phase {
            Phase::Still => None,
            // What unblocks the situation is a message, not the passing of time.
            Phase::Waiting { reported: true, .. } if line.is_dry() => None,
            Phase::Waiting { since, .. } => Some(since + 1),
            Phase::Audible { reported_at } => {
                let due = reported_at + u64::from(line.rate / POSITIONS_PER_SECOND);
                Some(self.timeline.next_start().map_or(due, |start| due.min(start + 1)))
            }
        };
        line.wake_at(next);
    }

    // --- Events ----------------------------------------------------------------------------

    fn emit(&self, event: EngineEvent) {
        (self.outside.events)(event);
    }

    fn report(&mut self) {
        self.report_next_failure();
        self.report_progress();
        self.report_silence();
    }

    fn report_paused(&self) {
        if let Some(heard) = self.timeline.heard() {
            let position = heard.position_at(self.played(), self.output_rate());
            self.emit(EngineEvent::Paused { position });
        }
    }

    /// Told as soon as it is known: there may still be time to prepare another one.
    fn report_next_failure(&mut self) {
        let next = self.mixer.next();
        let failed = next.and_then(|next| Some((next.entry, next.failure()?.clone())));
        if let Some((entry, error)) = failed {
            self.mixer.set_next(None);
            self.emit(EngineEvent::NextFailed { entry, error });
        }
    }

    fn report_progress(&mut self) {
        let (played, rate) = (self.played(), self.output_rate());
        while let Some(heard) = self.timeline.heard() {
            let entry = heard.entry;
            // A track may have ended since the last step: it was not heard past its end.
            let until = self.timeline.next_start().map_or(played, |next| played.min(next));
            let position = heard.position_at(until, rate);
            match self.phase {
                // Not when the next track starts right at `since`: nothing of this one was heard.
                Phase::Waiting { since, .. } if until > since => {
                    self.phase = Phase::Audible { reported_at: until };
                    self.losses = 0;
                    self.emit(EngineEvent::Started { entry, position });
                }
                Phase::Audible { reported_at }
                    if until - reported_at >= u64::from(rate / POSITIONS_PER_SECOND) =>
                {
                    self.phase = Phase::Audible { reported_at: until };
                    self.emit(EngineEvent::Position { entry, position });
                }
                _ => {}
            }
            self.ask_for_next(position);
            if !self.is_playing() || !self.timeline.advance(played) {
                return;
            }
            let since = self.timeline.heard().map_or(played, |heard| heard.start);
            self.phase = Phase::Waiting { since, reported: true };
        }
    }

    /// `position`: where the user is in the track being heard.
    fn ask_for_next(&mut self, position: Duration) {
        let Some(current) = self.mixer.current() else { return };
        let is_heard = self.timeline.heard().is_some_and(|heard| heard.feed == current.id);
        if !is_heard
            || !matches!(self.phase, Phase::Audible { .. })
            || self.asked_after == Some(current.id)
        {
            return;
        }
        let lead = frames_in(NEXT_LEAD + self.settings.crossfade, MIX_RATE);
        let position = frames_in(position, MIX_RATE);
        // Of a track whose length is unknown, any moment may be the last.
        if current.length().is_none_or(|length| length.saturating_sub(position) <= lead) {
            self.asked_after = Some(current.id);
            self.emit(EngineEvent::NextNeeded { entry: current.entry });
        }
    }

    /// Tells why nothing is heard, once everything there was to hear was heard.
    fn report_silence(&mut self) {
        if !self.line.as_ref().is_none_or(Line::is_dry) {
            return;
        }
        let Some(current) = self.mixer.current() else { return };
        let entry = current.entry;
        if let Some(error) = current.failure().cloned() {
            self.unload();
            self.emit(EngineEvent::Failed { entry, error });
        } else if self.is_playing() && current.is_over() && self.mixer.next().is_none() {
            self.unload();
            self.emit(EngineEvent::Finished { entry });
        } else if self.is_playing() && !matches!(self.phase, Phase::Waiting { reported: true, .. })
        {
            let since = self.line.as_ref().map_or(0, Line::next_to_hear);
            self.phase = Phase::Waiting { since, reported: true };
            self.emit(EngineEvent::Buffering { entry });
        }
    }
}
