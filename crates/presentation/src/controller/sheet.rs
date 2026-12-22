//! The sheet that slides from the bottom: actions on an item, playlists, timer, devices.

use std::sync::Arc;

use sillon_application::{
    library::{MediaItem, PlaylistEdit},
    ports::PlaylistDetail,
};
use sillon_domain::{MediaUri, Playlist, Track};

use super::{Controller, playback::Purpose};
use crate::{
    ItemAction, MenuEntry, Route, SheetView, describe::item_card, message::Answer, page::Page,
    screen::Region,
};

#[derive(Clone, Debug)]
pub enum Sheet {
    Actions {
        item: MediaItem,
    },
    /// Where to add these tracks.
    PickPlaylist {
        tracks: Vec<Track>,
    },
    /// A playlist to create, with these tracks in it.
    NewPlaylist {
        tracks: Vec<Track>,
    },
    EditPlaylist {
        playlist: Playlist,
    },
    ConfirmDelete {
        playlist: Playlist,
    },
    SleepTimer,
    Devices,
}

impl Controller {
    pub(super) fn set_sheet(&mut self, sheet: Option<Sheet>) {
        self.sheet = sheet;
        self.touch(&[Region::Sheet]);
    }

    pub(super) fn show_actions(&mut self, uri: &MediaUri) {
        match self.find(uri) {
            Some(item) => self.set_sheet(Some(Sheet::Actions { item })),
            None => log::warn!("nothing on screen has the address of these actions"),
        }
    }

    pub(super) fn sheet_view(&self) -> Option<SheetView> {
        Some(match self.sheet.as_ref()? {
            Sheet::Actions { item } => {
                SheetView::Actions { item: item_card(item), entries: self.actions_of(item) }
            }
            Sheet::PickPlaylist { .. } => {
                let editable = |playlist: &Playlist| self.is_editable(&playlist.clone().into());
                SheetView::PlaylistPicker { playlists: self.library.picker(editable) }
            }
            Sheet::NewPlaylist { .. } => SheetView::PlaylistEditor {
                name: Arc::default(),
                description: Arc::default(),
                creating: true,
            },
            Sheet::EditPlaylist { playlist } => SheetView::PlaylistEditor {
                name: Arc::clone(&playlist.name),
                description: Arc::clone(&playlist.description),
                creating: false,
            },
            Sheet::ConfirmDelete { playlist } => {
                SheetView::ConfirmDelete { name: Arc::clone(&playlist.name) }
            }
            Sheet::SleepTimer => {
                SheetView::SleepTimer { active_minutes: self.sleep_minutes(self.now()) }
            }
            Sheet::Devices => SheetView::Devices,
        })
    }

    fn owns(&self, playlist: &Playlist) -> bool {
        self.user() == Some(&playlist.owner.id)
    }

    /// The playlist on screen, when the user may change its tracks.
    fn editable_page(&self) -> Option<PlaylistDetail> {
        let Some(Page::Collection(page)) = &self.page else { return None };
        page.playlist().filter(|detail| self.is_editable(&detail.playlist.clone().into()))
    }

    fn actions_of(&self, item: &MediaItem) -> Vec<MenuEntry> {
        let saved = self.is_saved(&item.uri());
        let entry = |action| MenuEntry { action, active: false };
        let like = MenuEntry { action: ItemAction::ToggleLike, active: saved };
        let here = self.page.as_ref().and_then(Page::uri);
        match item {
            MediaItem::Track(track) => {
                let in_playlist = self.editable_page().is_some_and(|detail| {
                    detail.tracks.is_some_and(|tracks| tracks.iter().any(|it| it.id == track.id))
                });
                let mut entries = vec![
                    entry(ItemAction::PlayNext),
                    entry(ItemAction::AddToQueue),
                    like,
                    entry(ItemAction::AddToPlaylist),
                ];
                if in_playlist {
                    entries.push(entry(ItemAction::RemoveFromPlaylist));
                }
                entries.push(entry(ItemAction::StartRadio));
                if here != Some(MediaUri::Album(track.album.id.clone())) {
                    entries.push(entry(ItemAction::GoToAlbum));
                }
                entries.push(entry(ItemAction::GoToArtist));
                entries
            }
            MediaItem::Album(_) => vec![
                entry(ItemAction::Play),
                entry(ItemAction::PlayNext),
                entry(ItemAction::AddToQueue),
                like,
                entry(ItemAction::AddToPlaylist),
                entry(ItemAction::GoToArtist),
            ],
            MediaItem::Artist(_) => vec![entry(ItemAction::Play), like],
            MediaItem::Playlist(playlist) => {
                let mut entries = vec![
                    entry(ItemAction::Play),
                    entry(ItemAction::PlayNext),
                    entry(ItemAction::AddToQueue),
                ];
                if self.owns(playlist) {
                    entries.push(entry(ItemAction::EditPlaylist));
                    entries.push(entry(ItemAction::DeletePlaylist));
                } else {
                    entries.push(like);
                }
                entries
            }
        }
    }

    /// Does what was chosen in the open sheet. The sheet closes, unless the choice leads to
    /// another one.
    pub(super) fn act(&mut self, action: ItemAction) {
        let Some(sheet) = self.sheet.take() else { return };
        self.touch(&[Region::Sheet]);
        match (sheet, action) {
            (Sheet::Actions { item }, action) => self.act_on(item, action),
            (Sheet::PickPlaylist { tracks }, ItemAction::AddTo(uri)) => {
                if let Some(MediaItem::Playlist(playlist)) = self.library.find(&uri) {
                    self.edit_playlist(playlist, PlaylistEdit::Append(tracks));
                }
            }
            (Sheet::PickPlaylist { tracks }, ItemAction::NewPlaylistWithTrack) => {
                self.set_sheet(Some(Sheet::NewPlaylist { tracks }));
            }
            (Sheet::ConfirmDelete { playlist }, ItemAction::ConfirmDeletePlaylist) => {
                self.delete_playlist(playlist);
            }
            (sheet, _) => self.sheet = Some(sheet),
        }
    }

    fn act_on(&mut self, item: MediaItem, action: ItemAction) {
        let uri = item.uri();
        match (action, item) {
            (ItemAction::Play, _) => self.with_tracks(uri, Purpose::Play { shuffled: None }),
            (ItemAction::PlayNext, MediaItem::Track(track)) => {
                self.cases.player.enqueue_next(vec![track]);
            }
            (ItemAction::PlayNext, _) => self.with_tracks(uri, Purpose::PlayNext),
            (ItemAction::AddToQueue, MediaItem::Track(track)) => {
                self.cases.player.enqueue(vec![track]);
            }
            (ItemAction::AddToQueue, _) => self.with_tracks(uri, Purpose::Enqueue),
            (ItemAction::ToggleLike, item) => {
                if self.is_saved(&uri) {
                    self.cases.library.remove(item);
                } else {
                    self.cases.library.add(item);
                }
            }
            (ItemAction::AddToPlaylist, MediaItem::Track(track)) => {
                self.set_sheet(Some(Sheet::PickPlaylist { tracks: vec![track] }));
            }
            (ItemAction::AddToPlaylist, _) => self.with_tracks(uri, Purpose::PickPlaylist),
            (ItemAction::RemoveFromPlaylist, MediaItem::Track(track)) => {
                self.edit_page(PlaylistEdit::Remove(vec![track.id]));
            }
            (ItemAction::StartRadio, MediaItem::Track(track)) => {
                self.cases.player.start_radio(track);
            }
            (ItemAction::GoToAlbum, MediaItem::Track(track)) => {
                self.navigate(|navigation| navigation.open(Route::Album(track.album.id)));
            }
            (
                ItemAction::GoToArtist,
                MediaItem::Track(Track { artists, .. })
                | MediaItem::Album(sillon_domain::Album { artists, .. }),
            ) => {
                if let Some(artist) = artists.into_iter().next() {
                    self.navigate(|navigation| navigation.open(Route::Artist(artist.id)));
                }
            }
            (ItemAction::EditPlaylist, MediaItem::Playlist(playlist)) => {
                self.set_sheet(Some(Sheet::EditPlaylist { playlist }));
            }
            (ItemAction::DeletePlaylist, MediaItem::Playlist(playlist)) => {
                self.set_sheet(Some(Sheet::ConfirmDelete { playlist }));
            }
            (action, _) => log::warn!("{action:?} does not apply to this item"),
        }
    }

    // --- Playlists -------------------------------------------------------------------------------

    pub(super) fn create_playlist(&mut self, name: &str, description: &str) {
        let tracks = match self.sheet.take() {
            Some(Sheet::NewPlaylist { tracks }) => tracks,
            _ => Vec::new(),
        };
        self.touch(&[Region::Sheet]);
        if !name.trim().is_empty() {
            self.cases.playlists.create(name.trim(), description.trim(), tracks);
        }
    }

    pub(super) fn rename_playlist(&mut self, name: &str, description: &str) {
        let Some(Sheet::EditPlaylist { playlist }) = self.sheet.take() else { return };
        self.touch(&[Region::Sheet]);
        if name.trim().is_empty() {
            return;
        }
        let edit = PlaylistEdit::Rename {
            name: name.trim().to_owned(),
            description: description.trim().to_owned(),
        };
        self.edit_playlist(playlist, edit);
    }

    pub(super) fn move_playlist_track(&self, from: usize, to: usize) {
        let Some(Page::Collection(page)) = &self.page else { return };
        if let Some((from, to)) = page.positions(from, to) {
            self.edit_page(PlaylistEdit::Move { from, to });
        }
    }

    fn delete_playlist(&mut self, playlist: Playlist) {
        let route = Route::Playlist(playlist.id.clone());
        self.cases.library.remove(playlist);
        self.navigate(|navigation| navigation.forget(&route));
    }

    /// Edits a playlist whose page may be open: the user must then see the change there.
    fn edit_playlist(&self, playlist: Playlist, edit: PlaylistEdit) {
        let open = self.editable_page().filter(|detail| detail.playlist.id == playlist.id);
        self.edit(&open.unwrap_or(PlaylistDetail { playlist, tracks: None }), edit);
    }

    fn edit_page(&self, edit: PlaylistEdit) {
        if let Some(shown) = self.editable_page() {
            self.edit(&shown, edit);
        }
    }

    fn edit(&self, shown: &PlaylistDetail, edit: PlaylistEdit) {
        let post = self.post();
        let sink = Arc::new(move |detail| post(Answer::PlaylistEdited(detail).into()));
        self.cases.playlists.edit(shown, edit, sink);
    }
}
