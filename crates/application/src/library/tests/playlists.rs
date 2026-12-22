use std::sync::Arc;

use proptest::prelude::*;
use sillon_domain::Playlist;

use super::{Received, World, failed, ids};
use crate::{
    Notice,
    library::{PlaylistEdit, Playlists, PlaylistsPorts},
    ports::{LibraryCache, PageCache, PlaylistDetail, PlaylistEditor, PortError},
    testing::{LibraryCall, sample},
};

impl World {
    pub(super) fn playlists(&self) -> Arc<Playlists> {
        Playlists::new(PlaylistsPorts {
            editor: self.remote.clone(),
            library: self.library.clone(),
            pages: self.pages.clone(),
            jobs: self.jobs(),
            events: self.events.sink(),
        })
    }

    /// The page kept on disk for a playlist.
    fn kept(&self, playlist: &Playlist) -> Option<PlaylistDetail> {
        let key = format!("playlist:{}", playlist.id);
        let entry = self.page_cache.get(&key, 0).unwrap();
        entry.map(|(text, _)| serde_json::from_str(&text).unwrap())
    }
}

/// An account with the playlists `other` and `mix`, the latter holding `content`, and `mix` as
/// shown on screen.
fn world_with(content: &str) -> (World, Arc<Playlists>, PlaylistDetail) {
    let world = World::new();
    world.remote.set_playlists(vec![sample::playlist("other"), sample::playlist("mix")]);
    world.remote.set_playlist_tracks(&"mix".into(), sample::tracks(content));
    world.sync().unwrap();
    world.events.take();
    let playlist = world.remote.playlist(&"mix".into()).unwrap();
    let playlists = world.playlists();
    let shown = PlaylistDetail { playlist, tracks: Some(sample::tracks(content)) };
    (world, playlists, shown)
}

fn track_ids(detail: &PlaylistDetail) -> Vec<&str> {
    ids(detail.tracks.as_deref().unwrap())
}

/// Adds tracks to a playlist whose page is not open.
fn append(playlists: &Arc<Playlists>, playlist: &Playlist, tracks: &str) {
    let unopened = PlaylistDetail { playlist: playlist.clone(), tracks: None };
    playlists.edit(&unopened, PlaylistEdit::Append(sample::tracks(tracks)), Arc::new(|_| {}));
}

fn rename(name: &str) -> PlaylistEdit {
    PlaylistEdit::Rename { name: name.into(), description: "Mine".into() }
}

#[test]
fn an_edit_shows_at_once_then_reaches_the_service() {
    for (edit, expected) in [
        (PlaylistEdit::Append(sample::tracks("d")), "a b a c d"),
        (PlaylistEdit::Remove(vec!["a".into()]), "b c"),
        (PlaylistEdit::Move { from: 3, to: 0 }, "c a b a"),
        (PlaylistEdit::Move { from: 0, to: 3 }, "b a c a"),
    ] {
        let (world, playlists, shown) = world_with("a b a c");
        let screen = Received::default();
        playlists.edit(&shown, edit.clone(), screen.sink());
        let expected: Vec<_> = expected.split(' ').collect();
        let after = screen.only();
        assert_eq!(track_ids(&after), expected, "{edit:?}");
        assert_eq!(after.playlist.total_tracks as usize, expected.len(), "{edit:?}");
        assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), ["a", "b", "a", "c"]);
        world.jobs.run_all();
        assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), expected, "{edit:?}");
        assert_eq!(screen.take(), [], "{edit:?}");
    }
}

#[test]
fn an_edit_keeps_the_page_and_the_listing_in_step() {
    let (world, playlists, shown) = world_with("a b");
    let screen = Received::default();
    playlists.edit(&shown, rename("Evening"), screen.sink());
    let renamed = screen.only();
    playlists.edit(&renamed, PlaylistEdit::Append(sample::tracks("c")), screen.sink());
    let edited = screen.only();
    assert_eq!(&*edited.playlist.name, "Evening");
    assert_eq!(&*edited.playlist.description, "Mine");
    assert_eq!(world.kept(&edited.playlist), Some(edited.clone()));
    let listed = world.library.playlists().unwrap();
    assert_eq!(listed, [sample::playlist("other"), edited.playlist]);
    world.jobs.run_all();
    assert_eq!(&*world.remote.playlist(&"mix".into()).unwrap().name, "Evening");
}

#[test]
fn a_refused_edit_is_undone_everywhere_with_a_notice() {
    let (world, playlists, shown) = world_with("a b");
    world.remote.script.fail(LibraryCall::RemoveTracks, PortError::Forbidden);
    let screen = Received::default();
    playlists.edit(&shown, PlaylistEdit::Remove(vec!["a".into()]), screen.sink());
    assert_eq!(track_ids(&screen.only()), ["b"]);
    world.events.take();
    world.jobs.run_all();
    assert_eq!(screen.only(), shown);
    assert_eq!(world.kept(&shown.playlist), Some(shown.clone()));
    assert_eq!(world.library.playlists().unwrap()[1], shown.playlist);
    assert_eq!(world.notices(), [failed(PortError::Forbidden)]);
}

#[test]
fn a_refused_edit_takes_down_those_made_on_top_of_it() {
    let (world, playlists, shown) = world_with("a b c");
    let screen = Received::default();
    playlists.edit(&shown, PlaylistEdit::Append(sample::tracks("d")), screen.sink());
    playlists.edit(&screen.only(), PlaylistEdit::Remove(vec!["a".into()]), screen.sink());
    playlists.edit(&screen.only(), PlaylistEdit::Move { from: 2, to: 0 }, screen.sink());
    assert_eq!(track_ids(&screen.only()), ["d", "b", "c"]);
    world.remote.script.fail_once(LibraryCall::RemoveTracks, PortError::Offline);
    world.jobs.run_all();
    // The move meant the playlist without `a`: sending it anyway would move the wrong track.
    assert_eq!(track_ids(&screen.only()), ["a", "b", "c", "d"]);
    assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), ["a", "b", "c", "d"]);
}

#[test]
fn positions_seen_before_an_undo_are_not_used_after_it() {
    let (world, playlists, shown) = world_with("a b c");
    let screen = Received::default();
    playlists.edit(&shown, PlaylistEdit::Remove(vec!["a".into()]), screen.sink());
    let outdated = screen.only();
    world.remote.script.fail_once(LibraryCall::RemoveTracks, PortError::Offline);
    world.jobs.run_all();
    screen.take();
    // The user drops a track before the screen had time to show that `a` is back.
    playlists.edit(&outdated, PlaylistEdit::Move { from: 0, to: 1 }, screen.sink());
    assert_eq!(track_ids(&screen.only()), ["a", "b", "c"]);
    world.jobs.run_all();
    assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), ["a", "b", "c"]);
}

#[test]
fn an_edit_that_changes_nothing_is_not_sent() {
    let (world, playlists, shown) = world_with("a b");
    let screen = Received::default();
    for edit in [
        PlaylistEdit::Append(vec![]),
        PlaylistEdit::Remove(vec!["z".into()]),
        PlaylistEdit::Move { from: 1, to: 1 },
        PlaylistEdit::Move { from: 0, to: 2 },
        PlaylistEdit::Move { from: 9, to: 0 },
    ] {
        playlists.edit(&shown, edit, screen.sink());
    }
    assert!(!world.jobs.run_one());
    assert_eq!(screen.take(), []);
}

#[test]
fn appending_from_anywhere_tells_when_it_is_done() {
    let (world, playlists, shown) = world_with("a");
    append(&playlists, &shown.playlist, "b c");
    assert_eq!(world.notices(), []);
    assert_eq!(world.library.playlists().unwrap()[1].total_tracks, 3);
    world.jobs.run_all();
    assert_eq!(world.notices(), [Notice::PlaylistUpdated { name: "Playlist mix".into() }]);
    assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), ["a", "b", "c"]);
    // Its content is not known here: a page without it would look like a hidden playlist.
    assert_eq!(world.kept(&shown.playlist), None);
}

#[test]
fn appending_from_anywhere_updates_the_page_seen_before() {
    let (world, playlists, shown) = world_with("a b");
    playlists.edit(&shown, PlaylistEdit::Remove(vec!["a".into()]), Arc::new(|_| {}));
    world.jobs.run_all();
    append(&playlists, &shown.playlist, "c");
    assert_eq!(track_ids(&world.kept(&shown.playlist).unwrap()), ["b", "c"]);
}

#[test]
fn appending_to_a_playlist_changed_elsewhere_does_not_revive_the_old_page() {
    let (world, playlists, shown) = world_with("a b");
    playlists.edit(&shown, PlaylistEdit::Remove(vec!["a".into()]), Arc::new(|_| {}));
    world.jobs.run_all();
    world.remote.set_playlist_tracks(&"mix".into(), sample::tracks("x y z"));
    world.sync().unwrap();
    let listed = world.library.playlists().unwrap().remove(1);
    append(&playlists, &listed, "c");
    let kept = world.kept(&listed).unwrap();
    assert_ne!(kept.playlist.snapshot, listed.snapshot, "the page must still look outdated");
    assert_eq!(world.library.playlists().unwrap()[1].total_tracks, 4);
}

#[test]
fn editing_an_outdated_page_does_not_make_it_look_current() {
    for refused in [false, true] {
        let (world, playlists, shown) = world_with("a b");
        world.remote.set_playlist_tracks(&"mix".into(), sample::tracks("a b elsewhere"));
        world.sync().unwrap();
        let current = world.library.playlists().unwrap().remove(1).snapshot;
        if refused {
            world.remote.script.fail(LibraryCall::AppendTracks, PortError::Forbidden);
        }
        let screen = Received::default();
        playlists.edit(&shown, PlaylistEdit::Append(sample::tracks("c")), screen.sink());
        assert_eq!(track_ids(&screen.only()), ["a", "b", "c"]);
        world.jobs.run_all();
        assert_eq!(world.library.playlists().unwrap()[1].snapshot, current);
        assert_ne!(world.kept(&shown.playlist).unwrap().playlist.snapshot, current);
    }
}

#[test]
fn a_new_playlist_appears_on_top_with_its_tracks() {
    let (world, playlists, _) = world_with("a");
    playlists.create("Evening", "Slow", sample::tracks("x y"));
    world.jobs.run_all();
    let created = world.library.playlists().unwrap().remove(0);
    assert_eq!((&*created.name, &*created.description), ("Evening", "Slow"));
    assert_eq!(created.total_tracks, 2);
    assert_eq!(ids(&world.remote.playlist_tracks(&created.id)), ["x", "y"]);
    assert_eq!(world.notices(), [Notice::PlaylistUpdated { name: "Evening".into() }]);
}

#[test]
fn a_playlist_the_service_refuses_to_create_leaves_only_a_notice() {
    let (world, playlists, _) = world_with("a");
    world.remote.script.fail(LibraryCall::CreatePlaylist, PortError::Offline);
    playlists.create("Evening", "", vec![]);
    world.jobs.run_all();
    assert_eq!(world.library.playlists().unwrap().len(), 2);
    assert_eq!(world.notices(), [failed(PortError::Offline)]);
}

#[test]
fn a_playlist_created_while_signing_out_is_not_listed_for_the_next_account() {
    let (world, playlists, _) = world_with("a");
    let (library, pages) = (world.library.clone(), world.pages.clone());
    world.remote.script.during(LibraryCall::CreatePlaylist, move || {
        library.clear();
        pages.clear();
    });
    playlists.create("Evening", "", vec![]);
    world.jobs.run_all();
    assert!(world.cache.playlists().unwrap().is_empty());
}

#[test]
fn an_edit_undone_after_signing_out_writes_nothing() {
    let (world, playlists, shown) = world_with("a b");
    let (library, pages) = (world.library.clone(), world.pages.clone());
    world.remote.script.fail(LibraryCall::MoveTrack, PortError::Unauthorized);
    world.remote.script.during(LibraryCall::MoveTrack, move || {
        library.clear();
        pages.clear();
    });
    playlists.edit(&shown, PlaylistEdit::Move { from: 0, to: 1 }, Arc::new(|_| {}));
    world.jobs.run_all();
    assert_eq!(world.kept(&shown.playlist), None);
    assert!(world.cache.is_empty());
}

fn edits() -> impl Strategy<Value = PlaylistEdit> {
    let track = (0usize..6).prop_map(|i| sample::track(&format!("t{i}")));
    prop_oneof![
        proptest::collection::vec(track.clone(), 0..3).prop_map(PlaylistEdit::Append),
        track.prop_map(|track| PlaylistEdit::Remove(vec![track.id])),
        (0usize..8, 0usize..8).prop_map(|(from, to)| PlaylistEdit::Move { from, to }),
    ]
}

proptest! {
    /// What the user sees is what the service ends up with, wherever requests fall in between.
    #[test]
    fn screen_and_service_agree_after_any_edits(
        edits in proptest::collection::vec((edits(), any::<bool>()), 0..12),
        failing in proptest::option::of(0usize..12),
    ) {
        let (world, playlists, mut shown) = world_with("t0 t1 t2 t3");
        let screen = Received::default();
        for (i, (edit, settle)) in edits.into_iter().enumerate() {
            if failing == Some(i) {
                for call in [LibraryCall::AppendTracks, LibraryCall::RemoveTracks, LibraryCall::MoveTrack] {
                    world.remote.script.fail_once(call, PortError::Offline);
                }
            }
            playlists.edit(&shown, edit, screen.sink());
            if settle {
                world.jobs.run_all();
            }
            if let Some(latest) = screen.take().pop() {
                shown = latest;
            }
        }
        world.jobs.run_all();
        shown = screen.take().pop().unwrap_or(shown);
        let remote = world.remote.playlist_tracks(&"mix".into());
        prop_assert_eq!(track_ids(&shown), ids(&remote));
        prop_assert_eq!(shown.playlist.total_tracks as usize, remote.len());
    }
}

#[test]
fn moves_are_expressed_as_the_service_expects() {
    // Both sides must read `to` as the final index, which the shared fake alone would not prove.
    let (world, _, _) = world_with("a b c d");
    world.remote.move_track(&"mix".into(), 0, 2).unwrap();
    assert_eq!(ids(&world.remote.playlist_tracks(&"mix".into())), ["b", "c", "a", "d"]);
}
