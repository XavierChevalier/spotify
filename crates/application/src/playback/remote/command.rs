use std::time::Duration;

use sillon_domain::{DeviceId, MediaUri, RepeatMode};

use crate::ports::{PlayRequest, PortResult, RemotePlayer};

/// Something to tell the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Play(PlayRequest),
    Resume,
    Pause,
    Next,
    Previous,
    Seek(Duration),
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    SetVolume(u8),
    Enqueue(MediaUri),
    Transfer { device: DeviceId, play: bool },
}

impl Command {
    pub fn send(&self, remote: &dyn RemotePlayer) -> PortResult<()> {
        match self {
            Self::Play(request) => remote.play(request),
            Self::Resume => remote.resume(),
            Self::Pause => remote.pause(),
            Self::Next => remote.next(),
            Self::Previous => remote.previous(),
            Self::Seek(position) => remote.seek(*position),
            Self::SetShuffle(on) => remote.set_shuffle(*on),
            Self::SetRepeat(mode) => remote.set_repeat(*mode),
            Self::SetVolume(percent) => remote.set_volume(*percent),
            Self::Enqueue(track) => remote.enqueue(track),
            Self::Transfer { device, play } => remote.transfer(device, *play),
        }
    }

    /// Worth waking a device up for.
    pub const fn starts_playback(&self) -> bool {
        matches!(self, Self::Play(_) | Self::Resume)
    }

    pub const fn changes_track(&self) -> bool {
        matches!(self, Self::Play(_) | Self::Next | Self::Previous)
    }

    /// What was asked after this command makes no sense if it fails.
    pub const fn is_essential(&self) -> bool {
        matches!(self, Self::Play(_) | Self::Resume | Self::Transfer { .. })
    }

    /// Whether `older`, not sent yet, is not worth sending anymore.
    pub const fn replaces(&self, older: &Self) -> bool {
        matches!(
            (self, older),
            (
                Self::Play(_),
                Self::Play(_)
                    | Self::Resume
                    | Self::Pause
                    | Self::Next
                    | Self::Previous
                    | Self::Seek(_),
            ) | (Self::SetShuffle(_), Self::SetShuffle(_))
                | (Self::SetRepeat(_), Self::SetRepeat(_))
                | (Self::SetVolume(_), Self::SetVolume(_))
                | (Self::Seek(_), Self::Seek(_))
                | (Self::Transfer { .. }, Self::Transfer { .. })
        )
    }
}
