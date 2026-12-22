use std::{sync::Arc, time::Duration};

use sillon_domain::TrackId;

use super::core::Cx;
use crate::{AppEvent, PlaybackSnapshot, PlaybackStatus, ports::MediaSessionState};

/// How far the position may be from what listeners extrapolate before they are told.
const TOLERANCE: Duration = Duration::from_millis(250);

/// Width of the artwork on the lock screen, in pixels.
const ARTWORK_WIDTH: u32 = 512;

/// Tells the application and the system what is playing, when it changes.
#[derive(Debug)]
pub(super) struct Publisher {
    snapshot: Arc<PlaybackSnapshot>,
    /// The last track known to be in the library.
    liked: Option<TrackId>,
    /// No media session until something plays, and none after the system stopped it.
    dismissed: bool,
    /// The media session needs an update even if the snapshot did not change.
    session_changed: bool,
    has_session: bool,
}

impl Publisher {
    pub fn new(snapshot: PlaybackSnapshot) -> Self {
        Self {
            snapshot: Arc::new(snapshot),
            liked: None,
            dismissed: true,
            session_changed: false,
            has_session: false,
        }
    }

    pub const fn snapshot(&self) -> &Arc<PlaybackSnapshot> {
        &self.snapshot
    }

    pub fn set_liked(&mut self, track: &TrackId, liked: bool) {
        if liked {
            self.liked = Some(track.clone());
        } else if self.liked.as_ref() == Some(track) {
            self.liked = None;
        }
        self.session_changed = true;
    }

    /// Removes the media session until something plays.
    pub const fn dismiss(&mut self) {
        self.dismissed = true;
        self.session_changed = true;
    }

    pub fn publish(&mut self, snapshot: PlaybackSnapshot, cx: &mut Cx<'_>) {
        if matches!(snapshot.status, PlaybackStatus::Playing | PlaybackStatus::Buffering) {
            self.dismissed = false;
        }
        if differs(&self.snapshot, &snapshot, cx.now) {
            self.snapshot = Arc::new(snapshot);
            self.session_changed = true;
            let event = AppEvent::Playback(Arc::clone(&self.snapshot));
            cx.run(move |core| (core.ports.events)(event));
        }
        if std::mem::take(&mut self.session_changed) {
            let session = (!self.dismissed).then(|| self.session(cx.now)).flatten();
            if session.is_some() || self.has_session {
                self.has_session = session.is_some();
                cx.run(move |core| core.ports.media_session.publish(session.as_ref()));
            }
        }
    }

    fn session(&self, now: Duration) -> Option<MediaSessionState> {
        let snapshot = &*self.snapshot;
        let track = &snapshot.current.as_ref()?.track;
        Some(MediaSessionState {
            title: Arc::clone(&track.title),
            artist: track.artist_line().into(),
            album: Arc::clone(&track.album.title),
            artwork_url: track.album.artwork.url_for(ARTWORK_WIDTH).cloned(),
            duration: track.duration,
            position: snapshot.position_at(now),
            playing: snapshot.status == PlaybackStatus::Playing,
            liked: self.liked.as_ref() == Some(&track.id),
            shuffle: snapshot.shuffled,
            repeat: snapshot.repeat,
        })
    }
}

/// Whether listeners would show something else with `new` than with `old`. The passing of time
/// is no difference: they extrapolate.
fn differs(old: &PlaybackSnapshot, new: &PlaybackSnapshot, now: Duration) -> bool {
    let sleep_moved = match (old.sleep_at, new.sleep_at) {
        (Some(old), Some(new)) => old.abs_diff(new) > TOLERANCE,
        (old, new) => old != new,
    };
    let retimed = PlaybackSnapshot {
        position: new.position,
        as_of: new.as_of,
        sleep_at: new.sleep_at,
        ..old.clone()
    };
    sleep_moved
        || old.position_at(now).abs_diff(new.position_at(now)) > TOLERANCE
        || retimed != *new
}
