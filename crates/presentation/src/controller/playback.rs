//! Starting music, following it, and doing things with the tracks of an item.

use std::{sync::Arc, time::Duration};

use sillon_application::{
    Notice, PlaybackSnapshot,
    library::MediaItem,
    playback::SleepTimer,
    ports::{MediaCommand, PortError, PortResult},
};
use sillon_domain::{Lyrics, MediaUri, PlayContext, Track, TrackId};

use super::{Controller, LyricsPanel, sheet::Sheet};
use crate::{
    BusyState, Tab,
    message::{Answer, Contents, Order},
    page::Selection,
    screen::Region,
};

/// What to do with tracks once they are known.
#[derive(Clone, Debug)]
pub enum Purpose {
    Play {
        shuffled: Option<bool>,
    },
    PlayNext,
    Enqueue,
    /// Choose a playlist for them.
    PickPlaylist,
}

impl Controller {
    // --- Starting --------------------------------------------------------------------------------

    pub(super) fn play_row(&mut self, row: usize) {
        if let Some(page) = &self.page {
            if let Some(selection) = page.selection(Some(row)) {
                self.play(selection, None);
            }
        } else if self.navigation.tab() == Tab::Search
            && let Some(track) = self.search.track(row).cloned()
        {
            self.remember_search();
            self.play_track(track);
        }
    }

    /// A track on its own. When it ends, similar ones follow if the user likes it so.
    fn play_track(&mut self, track: Track) {
        let context = PlayContext::Tracks;
        self.play(Selection { context, tracks: vec![track], start: Some(0), item: None }, None);
    }

    fn play(&mut self, selection: Selection, shuffled: Option<bool>) {
        let Selection { context, tracks, start, item } = selection;
        let chosen = start.and_then(|start| tracks.get(start));
        if let Some(track) = chosen.filter(|track| !track.playable) {
            self.notify(Notice::TrackUnavailable { title: Arc::clone(&track.title) });
            return;
        }
        self.origin = item.as_ref().map(|item| (context.clone(), name(item)));
        if let Some(item) = item {
            self.cases.home.played(item);
        }
        self.cases.player.play(context, tracks, start, shuffled);
    }

    /// The button of a page or a card. It pauses what it started.
    pub(super) fn play_all(&mut self, uri: Option<MediaUri>, shuffled: Option<bool>) {
        let page = self.page.as_ref().filter(|page| uri.is_none() || page.uri() == uri);
        let context = page.map(crate::page::Page::context);
        let playing = self.playback.context.as_ref().filter(|_| self.playback.current.is_some());
        let same = match (&context, &uri) {
            (Some(context), _) => playing == Some(context),
            (None, Some(uri)) => playing.and_then(PlayContext::uri).as_ref() == Some(uri),
            (None, None) => return,
        };
        if same && shuffled.is_none() {
            self.cases.player.toggle();
        } else if let Some(selection) = page.and_then(|page| page.selection(None)) {
            self.play(selection, shuffled);
        } else if let Some(uri) = uri {
            self.with_tracks(uri, Purpose::Play { shuffled });
        }
    }

    // --- The tracks of an item -------------------------------------------------------------------

    /// Finds the tracks of an item, at once or from the service, then does something with them.
    pub(super) fn with_tracks(&mut self, uri: MediaUri, purpose: Purpose) {
        let (post, browse) = (self.post(), Arc::clone(&self.cases.browse));
        let mut order = || {
            self.last_order.0 += 1;
            self.orders.push((self.last_order, purpose.clone()));
            self.last_order
        };
        match uri {
            MediaUri::Track(_) => match self.find(&uri) {
                Some(MediaItem::Track(track)) => {
                    let contents = Contents { item: track.clone().into(), tracks: vec![track] };
                    self.fulfil(purpose, contents);
                }
                _ => log::warn!("nothing on screen has the address of this track"),
            },
            MediaUri::Album(id) => {
                let order = order();
                let contents = |detail: sillon_application::ports::AlbumDetail| Contents {
                    item: detail.album.into(),
                    tracks: detail.tracks,
                };
                browse.album(
                    &id,
                    Arc::new(move |result| {
                        post(Answer::Tracks(order, result.map(contents)).into());
                    }),
                );
            }
            MediaUri::Playlist(id) => {
                let order = order();
                let contents = |detail: sillon_application::ports::PlaylistDetail| Contents {
                    item: detail.playlist.into(),
                    tracks: detail.tracks.unwrap_or_default(),
                };
                browse.playlist(
                    &id,
                    Arc::new(move |result| {
                        post(Answer::Tracks(order, result.map(contents)).into());
                    }),
                );
            }
            MediaUri::Artist(id) => {
                let order = order();
                let contents = |page: sillon_application::library::ArtistPage| Contents {
                    item: page.artist.into(),
                    tracks: page.popular,
                };
                browse.artist(
                    &id,
                    Arc::new(move |result| {
                        post(Answer::Tracks(order, result.map(contents)).into());
                    }),
                );
            }
        }
    }

    pub(super) fn tracks_loaded(&mut self, order: Order, result: PortResult<Contents>) {
        // A page comes twice when the service knows better: the first version was good enough.
        let known = self.orders.iter().position(|(known, _)| *known == order);
        let Some((_, purpose)) = known.map(|index| self.orders.swap_remove(index)) else { return };
        match result {
            Ok(contents) => self.fulfil(purpose, contents),
            Err(error) => self.notify(Notice::ActionFailed(error)),
        }
    }

    fn fulfil(&mut self, purpose: Purpose, contents: Contents) {
        let Contents { item, tracks } = contents;
        let context = match &item {
            MediaItem::Track(_) => PlayContext::Tracks,
            MediaItem::Album(album) => PlayContext::Album(album.id.clone()),
            MediaItem::Artist(artist) => PlayContext::Artist(artist.id.clone()),
            MediaItem::Playlist(playlist) => PlayContext::Playlist(playlist.id.clone()),
        };
        match purpose {
            Purpose::Play { shuffled } => {
                let whole = !matches!(item, MediaItem::Track(_));
                let start = (!whole).then_some(0);
                let item = whole.then_some(item);
                self.play(Selection { context, tracks, start, item }, shuffled);
            }
            // The service hides the tracks of this item.
            _ if tracks.is_empty() => self.notify(Notice::ActionFailed(PortError::Forbidden)),
            Purpose::PlayNext => self.cases.player.enqueue_next(tracks),
            Purpose::Enqueue => self.cases.player.enqueue(tracks),
            Purpose::PickPlaylist => self.set_sheet(Some(Sheet::PickPlaylist { tracks })),
        }
    }

    // --- Following -------------------------------------------------------------------------------

    pub(super) fn playback_changed(&mut self, snapshot: Arc<PlaybackSnapshot>) {
        let before = std::mem::replace(&mut self.playback, snapshot);
        self.touch(&[Region::Player, Region::Queue, Region::Lyrics, Region::Devices]);
        let same_track = track_id(&before) == track_id(&self.playback);
        if !same_track {
            self.tell_player_what_is_liked();
            self.load_lyrics(false);
        }
        if !same_track
            || before.status != self.playback.status
            || before.context != self.playback.context
        {
            // Which row is marked, and whether the button plays or pauses.
            self.touch(&[Region::Page, Region::Search]);
        }
        if before.output != self.playback.output {
            self.touch(&[Region::Settings]);
        }
    }

    /// The notification shows a heart too.
    pub(super) fn tell_player_what_is_liked(&self) {
        if let Some(entry) = &self.playback.current {
            let liked = self.is_saved(&entry.track.uri());
            self.cases.player.set_liked(&entry.track.id, liked);
        }
    }

    pub(super) fn media_command(&mut self, command: MediaCommand) {
        if command == MediaCommand::ToggleLike {
            if let Some(entry) = self.playback.current.clone() {
                self.toggle_like(&entry.track.uri());
            }
        } else {
            self.cases.player.handle(command);
        }
    }

    pub(super) fn set_sleep_timer(&mut self, timer: Option<Duration>) {
        self.cases.player.set_sleep_timer(timer.map(|after| {
            if after.is_zero() { SleepTimer::EndOfTrack } else { SleepTimer::After(after) }
        }));
        self.set_sheet(None);
    }

    pub(super) fn show_devices(&mut self) {
        self.devices.busy = BusyState::Loading;
        let post = self.post();
        self.cases.player.devices(move |result| post(Answer::Devices(result).into()));
        self.touch(&[Region::Devices]);
        self.set_sheet(Some(Sheet::Devices));
    }

    // --- Lyrics ----------------------------------------------------------------------------------

    /// Fetches the lyrics of the current track, if the player shows. `again`: even when the last
    /// attempt failed.
    pub(super) fn load_lyrics(&mut self, again: bool) {
        let Some(track) = track_id(&self.playback).filter(|_| self.navigation.is_player_open())
        else {
            return;
        };
        let known = self.lyrics.track.as_ref() == Some(track);
        if known && !(again && matches!(self.lyrics.busy, BusyState::Failed(_))) {
            return;
        }
        let track = track.clone();
        self.lyrics =
            LyricsPanel { track: Some(track.clone()), busy: BusyState::Loading, lyrics: None };
        let (post, id) = (self.post(), track.clone());
        self.cases.browse.lyrics(
            &track,
            Arc::new(move |result| post(Answer::Lyrics(id.clone(), result).into())),
        );
        self.touch(&[Region::Lyrics, Region::Player]);
    }

    pub(super) fn lyrics_loaded(
        &mut self,
        track: &TrackId,
        result: PortResult<Option<Arc<Lyrics>>>,
    ) {
        if self.lyrics.track.as_ref() != Some(track) {
            return;
        }
        match result {
            Ok(lyrics) => {
                self.lyrics.lyrics = lyrics;
                self.lyrics.busy = BusyState::Ready;
            }
            Err(error) => self.lyrics.busy = BusyState::Failed(error),
        }
        self.touch(&[Region::Lyrics, Region::Player]);
    }
}

fn track_id(playback: &PlaybackSnapshot) -> Option<&TrackId> {
    playback.current.as_ref().map(|entry| &entry.track.id)
}

fn name(item: &MediaItem) -> Arc<str> {
    Arc::clone(match item {
        MediaItem::Track(track) => &track.title,
        MediaItem::Album(album) => &album.title,
        MediaItem::Artist(artist) => &artist.name,
        MediaItem::Playlist(playlist) => &playlist.name,
    })
}
