use sillon_application::{
    ports::{PlaylistDetail, PortError},
    testing::{CatalogCall, sample},
};
use sillon_domain::{Playlist, UserRef};
use sillon_presentation::{BusyState, Intent, ItemAction, Route, SheetView};

use crate::harness::{App, Outside, publish_album, publish_playlist, titles};

/// The playlist is in the library, its page was never opened.
fn with_unopened_playlist(tracks: &str) -> App {
    let outside = Outside::default();
    let playlist = publish_playlist(&outside, "p", tracks);
    outside.account.set_playlist_tracks(&playlist.id, sample::tracks(tracks));
    publish_album(&outside, "x", "new");
    App::signed_in(outside)
}

fn with_playlist(tracks: &str) -> App {
    let mut app = with_unopened_playlist(tracks);
    app.send(Intent::Open(Route::Playlist("p".into())));
    app
}

/// Adds the track being played to the playlist, without leaving its page.
fn add_from_the_player(app: &mut App) {
    app.send(Intent::PlayAll { uri: Some(sample::album("x").uri()), shuffled: None });
    app.send(Intent::SetPlayerOpen(true));
    app.send(Intent::ShowActions(sample::track("new").uri()));
    app.send(Intent::Act(ItemAction::AddToPlaylist));
    app.send_only(Intent::Act(ItemAction::AddTo(sample::playlist("p").uri())));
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
fn a_track_added_from_the_player_shows_on_the_page_behind() {
    let mut app = with_playlist("a");
    add_from_the_player(&mut app);
    let page = app.screen().collection;
    assert_eq!(titles(&page.tracks), ["Track a", "Track new"], "at once");
    assert_eq!(page.header.track_count, 2);
    app.settle();
    assert_eq!(ids(&app), ["a", "new"]);
}

#[test]
fn a_track_added_to_an_outdated_page_shows_without_making_it_look_current() {
    let mut app = with_playlist("a");
    app.outside.account.set_playlist_tracks(&"p".into(), sample::tracks("a elsewhere"));
    app.send(Intent::Online(false));
    app.send(Intent::Online(true));
    add_from_the_player(&mut app);
    assert_eq!(titles(&app.screen().collection.tracks), ["Track a", "Track new"]);
    app.settle();

    let playlist = Playlist { snapshot: "later".into(), ..sample::playlist("p") };
    let tracks = Some(app.outside.account.playlist_tracks(&playlist.id));
    app.outside.catalog.add_playlist(PlaylistDetail { playlist, tracks });
    app.send(Intent::SetPlayerOpen(false));
    app.send(Intent::Back);
    app.send(Intent::Open(Route::Playlist("p".into())));
    let page = app.screen().collection;
    assert_eq!(titles(&page.tracks), ["Track a", "Track elsewhere", "Track new"]);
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
fn renaming_a_playlist_before_its_tracks_are_known_does_not_empty_it() {
    for busy in [BusyState::Loading, BusyState::Failed(PortError::Offline)] {
        let mut app = with_unopened_playlist("a b");
        app.send_only(Intent::Open(Route::Playlist("p".into())));
        if busy != BusyState::Loading {
            app.outside.catalog.script.fail_once(CatalogCall::Playlist, PortError::Offline);
            app.settle();
        }
        app.send_only(Intent::ShowActions(sample::playlist("p").uri()));
        app.send_only(Intent::Act(ItemAction::EditPlaylist));
        app.send_only(Intent::RenamePlaylist { name: "Rain".into(), description: String::new() });
        let page = app.screen().collection;
        assert_eq!(&*page.header.title, "Rain", "{busy:?}");
        assert_eq!((page.busy, page.hidden_content), (busy.clone(), false));

        app.settle();
        app.send(Intent::Back);
        app.send(Intent::Open(Route::Playlist("p".into())));
        let page = app.screen().collection;
        assert_eq!(titles(&page.tracks), ["Track a", "Track b"], "{busy:?}");
    }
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
