use sillon_application::testing::sample;
use sillon_domain::UserRef;
use sillon_presentation::{Intent, ItemAction, Route, SheetView};

use crate::harness::{App, Outside, publish_album, publish_playlist, titles};

fn with_playlist(tracks: &str) -> App {
    let outside = Outside::default();
    let playlist = publish_playlist(&outside, "p", tracks);
    outside.account.set_playlist_tracks(&playlist.id, sample::tracks(tracks));
    publish_album(&outside, "x", "new");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Playlist("p".into())));
    app
}

fn ids(app: &App) -> Vec<String> {
    let tracks = app.outside.account.playlist_tracks(&"p".into());
    tracks.iter().map(|track| track.id.to_string()).collect()
}

#[test]
fn a_track_leaves_a_playlist_from_its_sheet() {
    let mut app = with_playlist("a b c");
    assert!(app.screen().collection.header.editable);
    app.send(Intent::ShowActions(sample::track("b").uri()));
    app.send_only(Intent::Act(ItemAction::RemoveFromPlaylist));
    assert_eq!(titles(&app.screen().collection.tracks), ["Track a", "Track c"], "at once");
    app.settle();
    assert_eq!(ids(&app), ["a", "c"]);
}

#[test]
fn a_track_moves_where_it_is_dropped() {
    let mut app = with_playlist("a b c");
    app.send(Intent::MovePlaylistTrack { from: 0, to: 2 });
    assert_eq!(titles(&app.screen().collection.tracks), ["Track b", "Track c", "Track a"]);
    assert_eq!(ids(&app), ["b", "c", "a"]);
}

#[test]
fn a_track_is_added_to_a_chosen_playlist() {
    let mut app = with_playlist("a");
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::ShowActions(sample::track("new").uri()));
    app.send(Intent::Act(ItemAction::AddToPlaylist));
    let SheetView::PlaylistPicker { playlists } = app.sheet() else { panic!("not the picker") };
    assert_eq!(playlists.len(), 1);
    app.send(Intent::Act(ItemAction::AddTo(playlists[0].uri.clone())));
    assert_eq!(ids(&app), ["a", "new"]);
    assert!(app.screen().sheet.is_none() && app.screen().notice.is_some());
}

#[test]
fn only_playlists_of_the_user_can_receive_tracks() {
    let outside = Outside::default();
    let mut followed = sample::playlist("followed");
    followed.owner = UserRef { id: "someone".into(), name: "Someone".into() };
    outside.account.set_playlists(vec![sample::playlist("mine"), followed]);
    publish_album(&outside, "x", "a");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::ShowActions(sample::track("a").uri()));
    app.send(Intent::Act(ItemAction::AddToPlaylist));
    let SheetView::PlaylistPicker { playlists } = app.sheet() else { panic!("not the picker") };
    assert_eq!(playlists.iter().map(|card| &*card.title).collect::<Vec<_>>(), ["Playlist mine"]);
}

#[test]
fn a_new_playlist_can_start_with_a_track() {
    let mut app = with_playlist("a");
    app.send(Intent::ShowActions(sample::track("a").uri()));
    app.send(Intent::Act(ItemAction::AddToPlaylist));
    app.send(Intent::Act(ItemAction::NewPlaylistWithTrack));
    assert!(matches!(app.sheet(), SheetView::PlaylistEditor { creating: true, .. }));
    app.send(Intent::CreatePlaylist { name: " Rain ".into(), description: String::new() });
    assert!(app.screen().sheet.is_none());
    let library = app.screen().library;
    let names: Vec<_> = library
        .items
        .iter()
        .filter_map(|item| match item {
            sillon_presentation::LibraryItem::Card(card) => Some(&*card.title),
            sillon_presentation::LibraryItem::LikedTracks { .. } => None,
        })
        .collect();
    assert_eq!(names, ["Rain", "Playlist p"]);
}

#[test]
fn a_playlist_needs_a_name() {
    let mut app = with_playlist("a");
    app.send(Intent::ShowCreatePlaylist);
    app.send(Intent::CreatePlaylist { name: "  ".into(), description: String::new() });
    assert_eq!(app.screen().library.items.len(), 1);
}

#[test]
fn renaming_shows_on_the_page_and_in_the_library() {
    let mut app = with_playlist("a b");
    app.send(Intent::ShowActions(sample::playlist("p").uri()));
    app.send(Intent::Act(ItemAction::EditPlaylist));
    let SheetView::PlaylistEditor { name, creating, .. } = app.sheet() else {
        panic!("not the editor")
    };
    assert_eq!((&*name, creating), ("Playlist p", false));
    app.send(Intent::RenamePlaylist { name: "Rain".into(), description: "Wet".into() });
    let page = app.screen().collection;
    assert_eq!((&*page.header.title, &*page.header.description), ("Rain", "Wet"));
    assert_eq!(page.tracks.len(), 2);
    assert_eq!(&*app.outside.account.playlist(&"p".into()).unwrap().name, "Rain");
}

#[test]
fn deleting_a_playlist_asks_first_then_closes_its_page() {
    let mut app = with_playlist("a");
    let uri = sample::playlist("p").uri();
    app.send(Intent::ShowActions(uri.clone()));
    app.send(Intent::Act(ItemAction::DeletePlaylist));
    assert_eq!(app.sheet(), SheetView::ConfirmDelete { name: "Playlist p".into() });
    assert!(app.outside.account.holds(&uri), "not yet");
    app.send(Intent::Act(ItemAction::ConfirmDeletePlaylist));
    assert!(!app.outside.account.holds(&uri));
    assert_eq!(app.screen().shell.page, None);
}
