use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use sillon_domain::{MediaUri, PlaylistId, Track, TrackId};

use super::{
    Library, Pages, browse,
    pages::Ticket,
    sequencer::{Effects, Sequencer},
};
use crate::{
    AppEvent, EventSink, Notice,
    ports::{JobRunner, PlaylistDetail, PlaylistEditor, PortResult},
};

/// Receives the playlist as it must now be shown: after an edit, and again if it is undone.
pub type PlaylistSink = Arc<dyn Fn(PlaylistDetail) + Send + Sync>;

/// A change to a playlist. Positions refer to the playlist as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistEdit {
    Rename {
        name: String,
        description: String,
    },
    Append(Vec<Track>),
    /// Removes every occurrence of these tracks.
    Remove(Vec<TrackId>),
    /// Moves the track at `from` so that it ends up at index `to`.
    Move {
        from: usize,
        to: usize,
    },
}

impl PlaylistEdit {
    /// The playlist once edited. Unchanged when the edit makes no sense for it.
    fn apply(&self, detail: &PlaylistDetail) -> PlaylistDetail {
        let mut detail = detail.clone();
        let playlist = &mut detail.playlist;
        match (self, &mut detail.tracks) {
            (Self::Rename { name, description }, _) => {
                playlist.name = name.as_str().into();
                playlist.description = description.as_str().into();
            }
            (Self::Append(added), tracks) => {
                playlist.total_tracks += added.len() as u32;
                if let Some(tracks) = tracks {
                    tracks.extend(added.iter().cloned());
                }
            }
            (Self::Remove(ids), Some(tracks)) => {
                let before = tracks.len();
                tracks.retain(|track| !ids.contains(&track.id));
                let removed = (before - tracks.len()) as u32;
                playlist.total_tracks = playlist.total_tracks.saturating_sub(removed);
            }
            (&Self::Move { from, to }, Some(tracks)) if from.max(to) < tracks.len() => {
                let track = tracks.remove(from);
                tracks.insert(to, track);
            }
            (Self::Remove(_) | Self::Move { .. }, _) => {}
        }
        detail
    }

    fn send(&self, editor: &dyn PlaylistEditor, id: &PlaylistId) -> PortResult<()> {
        match self {
            Self::Rename { name, description } => editor.update_details(id, name, description),
            Self::Append(tracks) => {
                editor.append(id, &tracks.iter().map(Track::uri).collect::<Vec<_>>())
            }
            Self::Remove(ids) => {
                let uris: Vec<_> = ids.iter().cloned().map(MediaUri::Track).collect();
                editor.remove(id, &uris)
            }
            &Self::Move { from, to } => editor.move_track(id, from, to),
        }
    }
}

/// A playlist whose edits have not all reached the service.
struct Draft {
    /// What the service holds.
    confirmed: PlaylistDetail,
    /// `confirmed` with every pending edit applied.
    shown: PlaylistDetail,
    /// Sent one at a time, because positions depend on the edits before.
    pending: VecDeque<PlaylistEdit>,
    sink: Option<PlaylistSink>,
    ticket: Ticket,
}

pub struct PlaylistsPorts {
    pub editor: Arc<dyn PlaylistEditor>,
    pub library: Arc<Library>,
    pub pages: Arc<Pages>,
    pub jobs: Arc<dyn JobRunner>,
    pub events: EventSink,
}

/// Edits the playlists of the user. Edits show at once; the kept page and the library listing
/// follow. If the service refuses one, it is undone together with those made after it, with a
/// notice.
pub struct Playlists {
    ports: PlaylistsPorts,
    drafts: Sequencer<HashMap<PlaylistId, Draft>>,
}

impl Playlists {
    pub fn new(ports: PlaylistsPorts) -> Arc<Self> {
        Arc::new(Self { ports, drafts: Sequencer::new(HashMap::new()) })
    }

    /// Creates a playlist holding `tracks`. It appears in the library once the service answered.
    pub fn create(self: &Arc<Self>, name: &str, description: &str, tracks: Vec<Track>) {
        let playlists = Arc::clone(self);
        let (name, description) = (name.to_owned(), description.to_owned());
        let generation = self.ports.library.generation();
        self.ports.jobs.run(Box::new(move || {
            match playlists.ports.editor.create(&name, &description) {
                Ok(playlist) => {
                    playlists.ports.library.playlist_created(generation, playlist.clone());
                    let empty = PlaylistDetail { playlist, tracks: Some(Vec::new()) };
                    playlists.start(&empty, PlaylistEdit::Append(tracks), None);
                }
                Err(error) => {
                    (playlists.ports.events)(AppEvent::Notice(Notice::ActionFailed(error)));
                }
            }
        }));
    }

    /// Edits a playlist. `shown` is what the user sees of it, without tracks when its page is not
    /// open; `sink` gets what to show next. Adding tracks tells when it is done: the user may be
    /// anywhere.
    pub fn edit(self: &Arc<Self>, shown: &PlaylistDetail, edit: PlaylistEdit, sink: PlaylistSink) {
        self.start(shown, edit, Some(sink));
    }

    fn start(
        self: &Arc<Self>,
        shown: &PlaylistDetail,
        edit: PlaylistEdit,
        sink: Option<PlaylistSink>,
    ) {
        let id = shown.playlist.id.clone();
        let key = browse::playlist_key(&id);
        let ticket = self.ports.pages.ticket();
        // For the same version on the service, the kept page has every edit made here.
        let kept = self.ports.pages.read::<PlaylistDetail>(&key).map(|(detail, _)| detail);
        let kept = kept.filter(|kept| kept.playlist.snapshot == shown.playlist.snapshot);
        let latest = kept.as_ref().unwrap_or(shown);
        let first = self.drafts.update(|drafts, effects| {
            let known = drafts.get_mut(&id);
            let base = known.as_ref().map_or(latest, |draft| &draft.shown);
            if matches!(edit, PlaylistEdit::Move { .. }) && !same_tracks(base, shown) {
                // An edit was undone and the user has not seen it yet: their positions mean
                // nothing here.
                if let Some(sink) = sink {
                    let base = base.clone();
                    effects.push(move || sink(base));
                }
                return false;
            }
            let next = edit.apply(base);
            if next == *base {
                return false;
            }
            let first = known.is_none();
            if first {
                let pages = Arc::clone(&self.ports.pages);
                effects.push(move || pages.hold(&key));
            }
            let draft = drafts.entry(id.clone()).or_insert_with(|| Draft {
                confirmed: latest.clone(),
                shown: latest.clone(),
                pending: VecDeque::new(),
                sink: None,
                ticket,
            });
            draft.shown = next;
            draft.pending.push_back(edit);
            draft.sink = sink.or(draft.sink.take());
            self.publish(effects, draft);
            first
        });
        if first {
            let playlists = Arc::clone(self);
            self.ports.jobs.run(Box::new(move || playlists.settle(&id)));
        }
    }

    /// Sends the pending edits of a playlist, one after the other.
    fn settle(&self, id: &PlaylistId) {
        let next = || self.drafts.read(|drafts| drafts.get(id)?.pending.front().cloned());
        while let Some(edit) = next() {
            let result = edit.send(self.ports.editor.as_ref(), id);
            self.drafts.update(|drafts, effects| {
                let Some(draft) = drafts.get_mut(id) else { return };
                let notice = match result {
                    Ok(()) => {
                        draft.confirmed = edit.apply(&draft.confirmed);
                        draft.pending.pop_front();
                        let name = Arc::clone(&draft.confirmed.playlist.name);
                        matches!(edit, PlaylistEdit::Append(_))
                            .then_some(Notice::PlaylistUpdated { name })
                    }
                    Err(error) => {
                        draft.pending.clear();
                        draft.shown = draft.confirmed.clone();
                        self.publish(effects, draft);
                        Some(Notice::ActionFailed(error))
                    }
                };
                if draft.pending.is_empty() {
                    drafts.remove(id);
                    let pages = Arc::clone(&self.ports.pages);
                    let key = browse::playlist_key(id);
                    effects.push(move || pages.release(&key));
                }
                if let Some(notice) = notice {
                    let events = Arc::clone(&self.ports.events);
                    effects.push(move || events(AppEvent::Notice(notice)));
                }
            });
        }
    }

    /// Brings the kept page, the listing and the screen in line with a draft.
    fn publish(&self, effects: &mut Effects, draft: &Draft) {
        let (pages, library) = (Arc::clone(&self.ports.pages), Arc::clone(&self.ports.library));
        let (detail, sink, ticket) = (draft.shown.clone(), draft.sink.clone(), draft.ticket);
        effects.push(move || {
            // Without its tracks the page would look like one the service hides.
            if detail.tracks.is_some() {
                pages.rewrite(ticket, &browse::playlist_key(&detail.playlist.id), &detail);
            }
            let mut playlist = detail.playlist.clone();
            // The edited page may be older than the listing, and must still look so.
            if let Some(listed) = library.listed_playlist(&playlist.id) {
                playlist.snapshot = listed.snapshot;
            }
            library.playlist_changed(playlist);
            if let Some(sink) = sink {
                sink(detail);
            }
        });
    }
}

fn same_tracks(a: &PlaylistDetail, b: &PlaylistDetail) -> bool {
    let ids = |detail: &PlaylistDetail| {
        let tracks = detail.tracks.as_deref().unwrap_or_default();
        tracks.iter().map(|track| track.id.clone()).collect::<Vec<_>>()
    };
    ids(a) == ids(b)
}
