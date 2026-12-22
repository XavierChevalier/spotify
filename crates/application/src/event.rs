//! What the use cases tell the outside. The presentation layer turns these into screens.

use std::{sync::Arc, time::Duration};

use sillon_domain::{Device, PlayContext, QueueEntry, RepeatMode, UserProfile};

use crate::ports::{LibraryKind, PortError};

#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    Account(AccountState),
    Playback(Arc<PlaybackSnapshot>),
    /// A listing of the local library copy changed: read it again.
    LibraryChanged(LibraryKind),
    Notice(Notice),
}

pub type EventSink = Arc<dyn Fn(AppEvent) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountState {
    SignedOut,
    /// Waiting for the user to authorize Sillon in the browser.
    Authorizing,
    SignedIn(UserProfile),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    /// Nothing loaded.
    #[default]
    Idle,
    /// Loading or waiting for data; will play as soon as possible.
    Buffering,
    Playing,
    Paused,
}

/// Who produces the sound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Output {
    /// Sillon itself, on this phone.
    #[default]
    InApp,
    /// Another player, controlled remotely. `None` until one is known.
    Remote(Option<Device>),
}

/// What the active output lets the user do. The UI hides the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Reorder, remove and jump inside the queue.
    pub edit_queue: bool,
    /// Crossfade, equalizer, normalization, mono.
    pub audio_effects: bool,
}

/// Complete, self-sufficient picture of playback at one instant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub output: Output,
    pub current: Option<QueueEntry>,
    pub context: Option<PlayContext>,
    /// Position at [`as_of`](Self::as_of). Use [`position_at`](Self::position_at) to read it.
    pub position: Duration,
    /// Monotonic clock reading when the snapshot was taken.
    pub as_of: Duration,
    pub shuffled: bool,
    pub repeat: RepeatMode,
    /// 0..=100 when the output lets us set it.
    pub volume: Option<u8>,
    /// What plays next; the first `manual_len` entries were queued by hand.
    pub upcoming: Arc<[QueueEntry]>,
    pub manual_len: usize,
    pub capabilities: Capabilities,
    /// Monotonic clock reading at which the sleep timer stops playback.
    pub sleep_at: Option<Duration>,
}

impl PlaybackSnapshot {
    /// Position extrapolated to the monotonic time `now`, never past the end of the track.
    pub fn position_at(&self, now: Duration) -> Duration {
        let elapsed = match self.status {
            PlaybackStatus::Playing => now.saturating_sub(self.as_of),
            _ => Duration::ZERO,
        };
        let end = self.current.as_ref().map_or(Duration::ZERO, |entry| entry.track.duration);
        (self.position + elapsed).min(end)
    }
}

/// Something worth a short message on screen. The wording belongs to the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// In-app playback is refused for this account: Sillon now drives the official player.
    SwitchedToRemote,
    /// Remote playback needs an open player: start the official app or a speaker.
    NoRemoteDevice,
    TrackUnavailable {
        title: Arc<str>,
    },
    AddedToQueue {
        count: usize,
    },
    PlaylistUpdated {
        name: Arc<str>,
    },
    /// The music played by Sillon belongs to another account than the one signed in.
    InAppAccountDiffers,
    /// The user asked to free the space taken by the caches.
    CacheCleared,
    /// An action could not be completed and was undone.
    ActionFailed(PortError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sample;

    #[test]
    fn position_advances_only_while_playing_and_stops_at_the_end() {
        let mut snapshot = PlaybackSnapshot {
            status: PlaybackStatus::Playing,
            current: Some(sample::entry(0, "a")),
            position: Duration::from_secs(10),
            as_of: Duration::from_secs(100),
            ..Default::default()
        };
        assert_eq!(snapshot.position_at(Duration::from_secs(105)), Duration::from_secs(15));
        assert_eq!(snapshot.position_at(Duration::from_secs(99)), Duration::from_secs(10));
        assert_eq!(snapshot.position_at(Duration::from_secs(9_999)), sample::TRACK_DURATION);
        snapshot.status = PlaybackStatus::Paused;
        assert_eq!(snapshot.position_at(Duration::from_secs(105)), Duration::from_secs(10));
    }
}
