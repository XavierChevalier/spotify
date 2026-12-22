use std::{path::PathBuf, sync::Arc, time::Duration};

use sillon_domain::RepeatMode;

use super::PortResult;

/// Time, injected so that tests control it.
pub trait Clock: Send + Sync {
    /// Monotonic, never goes back. For durations.
    fn monotonic(&self) -> Duration;
    /// Milliseconds since the Unix epoch. For timestamps that are stored.
    fn unix_ms(&self) -> u64;
}

/// Randomness, injected so that shuffles are reproducible in tests.
pub trait Entropy: Send + Sync {
    /// Cryptographically secure in production: also used for OAuth state and PKCE.
    fn fill(&self, bytes: &mut [u8]);

    fn seed(&self) -> u64 {
        let mut bytes = [0; 8];
        self.fill(&mut bytes);
        u64::from_le_bytes(bytes)
    }
}

pub type Job = Box<dyn FnOnce() + Send>;

/// Runs slow work off the calling thread.
pub trait JobRunner: Send + Sync {
    fn run(&self, job: Job);
}

pub trait BrowserLauncher: Send + Sync {
    fn open(&self, url: &str) -> PortResult<()>;
}

/// Wakes up the official player app so that it becomes available as a remote device.
pub trait PlayerAppLauncher: Send + Sync {
    /// `Err(Unsupported)` when it is not installed.
    fn launch(&self) -> PortResult<()>;
}

/// What the music asks of the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionActivity {
    /// Heard right now.
    Playing,
    /// Wanted, and on its way: the phone has to stay awake to receive it.
    Loading,
    /// Silent for as long as another app needs the output, then back by itself. The system only
    /// allows that to an app that stayed in the foreground.
    Interrupted,
    #[default]
    Paused,
}

/// What the system shows on the lock screen, in the notification and on Bluetooth devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaSessionState {
    pub title: Arc<str>,
    pub artist: Arc<str>,
    pub album: Arc<str>,
    pub artwork_url: Option<Arc<str>>,
    pub duration: Duration,
    pub position: Duration,
    pub activity: SessionActivity,
    pub liked: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

/// A command from the system: notification, headset, car, assistant…
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCommand {
    Play,
    Pause,
    TogglePlay,
    Next,
    Previous,
    Stop,
    SeekTo(Duration),
    ToggleLike,
    /// Another app needs the audio output for a moment (call, navigation).
    FocusLostTransient,
    FocusLost,
    FocusGained,
    /// Headphones were unplugged: never keep playing on the loudspeaker.
    BecomingNoisy,
}

pub trait MediaSession: Send + Sync {
    /// `None` ends the session and removes the notification.
    fn publish(&self, state: Option<&MediaSessionState>);
}

/// Artwork already on the device, for the parts of the system that read images from files.
pub trait ArtworkFiles: Send + Sync {
    /// `None` when it has not been downloaded yet.
    fn path(&self, url: &str) -> Option<PathBuf>;
}

/// Encoded images (JPEG, PNG or WebP), from the device or from the network.
pub trait ArtworkSource: Send + Sync {
    /// Returns at once and calls `done` later from a worker thread, where decoding can happen.
    /// `None` when the image could not be had.
    fn request(&self, url: &str, done: Box<dyn FnOnce(Option<Vec<u8>>) + Send>);
}
