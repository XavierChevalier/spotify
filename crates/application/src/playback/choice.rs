use serde::{Deserialize, Serialize};

/// Who should produce the sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaybackMode {
    /// Sillon itself when it can, a remote device otherwise.
    #[default]
    Automatic,
    InApp,
    Remote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Active {
    InApp,
    Remote,
}

/// Everything that decides which strategy plays.
#[derive(Debug, Default)]
pub(super) struct Choice {
    /// `None` until chosen: a restored mode does not override a newer one.
    pub mode: Option<PlaybackMode>,
    pub in_app_enabled: bool,
    /// The service refused in-app playback since the start of the process.
    pub refused: bool,
    /// The user picked a device: stay on it whatever the mode.
    pub on_device: bool,
}

impl Choice {
    pub fn mode(&self) -> PlaybackMode {
        self.mode.unwrap_or_default()
    }

    pub fn wanted(&self) -> Active {
        let in_app = match self.mode() {
            PlaybackMode::Automatic => !self.refused,
            PlaybackMode::InApp => true,
            PlaybackMode::Remote => false,
        };
        if in_app && self.in_app_enabled && !self.on_device {
            Active::InApp
        } else {
            Active::Remote
        }
    }
}
