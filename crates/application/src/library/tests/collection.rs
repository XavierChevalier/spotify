use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use proptest::prelude::*;
use sillon_domain::{Playlist, Track};

use super::{Received, World, failed, ids, uri};
use crate::{
    library::{Library, LibraryPorts, MediaItem},
    ports::{LibraryKind, PortError, PortResult, RemoteLibrary},
    testing::{LibraryCall, sample},
};

fn many_tracks(count: usize) -> Vec<Track> {
    (0..count).map(|i| sample::track(&format!("t{i}"))).collect()
}

/// An account with something in each listing, two entries per page.
fn furnished() -> World {
    let world = World::new();
    world.remote.set_page_size(2);
    world.remote.set_liked(sample::tracks("a b c d e"));
    world.remote.set_albums(["f", "g", "h"].map(sample::album).to_vec());
    world.remote.set_artists(["i"].map(sample::artist).to_vec());
    world.remote.set_playlists(["j", "k", "l"].map(sample::playlist).to_vec());
    world
}

fn synced() -> World {
    let world = furnished();
    world.sync().unwrap();
    world.events.take();
    world
}

// --- Synchronizing -----------------------------------------------------------------------------

#[test]
fn the_first_sync_copies_every_listing() {
    let world = furnished();
    assert_eq!(world.sync(), Ok(()));
    let library = &world.library;
    assert_eq!(library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(library.albums().unwrap(), ["f", "g", "h"].map(sample::album));
    assert_eq!(library.artists().unwrap(), ["i"].map(sample::artist));
    assert_eq!(library.playlists().unwrap(), ["j", "k", "l"].map(sample::playlist));
    let mut changes = world.changes();
    changes.sort_by_key(|kind| format!("{kind:?}"));
    assert_eq!(
        changes,
        [
            LibraryKind::Albums,
            LibraryKind::Artists,
            LibraryKind::LikedTracks,
            LibraryKind::Playlists
        ]
    );
}

#[test]
fn an_unchanged_listing_costs_one_page_and_announces_nothing() {
    let world = synced();
    let before = world.remote.script.calls(LibraryCall::LikedTracks);
    assert_eq!(world.sync(), Ok(()));
    assert_eq!(world.remote.script.calls(LibraryCall::LikedTracks), before + 1);
    assert_eq!(world.changes(), []);
}

#[test]
fn entries_the_service_counts_without_describing_do_not_defeat_the_early_stop() {
    let world = furnished();
    world.remote.set_unlisted(3);
    world.sync().unwrap();
    let before = world.remote.script.calls(LibraryCall::LikedTracks);
    world.sync().unwrap();
    assert_eq!(world.remote.script.calls(LibraryCall::LikedTracks), before + 1);
}

#[test]
fn only_what_changed_elsewhere_is_announced() {
    let world = synced();
    world.remote.add(&[uri("album:new")]).unwrap();
    world.sync().unwrap();
    assert_eq!(world.changes(), [LibraryKind::Albums]);
    assert_eq!(world.library.albums().unwrap()[0], sample::album("new"));
}

#[test]
fn a_track_removed_elsewhere_disappears_wherever_it_stood() {
    let world = synced();
    world.remote.remove(&[uri("track:e")]).unwrap();
    world.sync().unwrap();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d"));
}

#[test]
fn a_playlist_edited_elsewhere_is_noticed_wherever_it_stands() {
    let world = synced();
    world.remote.set_playlist_tracks(&"l".into(), sample::tracks("x y"));
    world.sync().unwrap();
    assert_eq!(world.changes(), [LibraryKind::Playlists]);
    assert_eq!(world.library.playlists().unwrap()[2].total_tracks, 2);
}

#[test]
fn new_descriptions_are_taken_from_the_first_page_alone() {
    let world = synced();
    let mut tracks = sample::tracks("a b c d e");
    tracks[1].playable = false;
    world.remote.set_liked(tracks.clone());
    let before = world.remote.script.calls(LibraryCall::LikedTracks);
    world.sync().unwrap();
    assert_eq!(world.library.liked_tracks().unwrap(), tracks);
    assert_eq!(world.remote.script.calls(LibraryCall::LikedTracks), before + 1);
}

#[test]
fn a_sync_asked_during_another_waits_for_it() {
    let world = furnished();
    let results = Received::default();
    world.library.sync(results.once());
    world.library.sync(results.once());
    assert!(world.library.is_syncing());
    assert_eq!(results.take(), []);
    world.jobs.run_all();
    assert_eq!(results.take(), [Ok(()), Ok(())]);
    assert!(!world.library.is_syncing());
    assert_eq!(world.remote.script.calls(LibraryCall::Artists), 1);
}

#[test]
fn a_rate_limited_sync_leaves_the_service_alone_then_resumes_where_it_stopped() {
    let world = furnished();
    let limit = |seconds| PortError::RateLimited { retry_after: Duration::from_secs(seconds) };
    let script = &world.remote.script;
    let remote = Arc::clone(&world.remote);
    // The third page of liked tracks is refused.
    script.during(LibraryCall::LikedTracks, || {});
    script.during(LibraryCall::LikedTracks, move || {
        remote.script.fail_once(LibraryCall::LikedTracks, limit(30));
    });
    assert_eq!(world.sync(), Err(limit(30)));
    assert_eq!(script.calls(LibraryCall::LikedTracks), 3);
    assert_eq!(world.library.liked_tracks().unwrap(), []);

    world.clock.advance(Duration::from_secs(10));
    assert_eq!(world.sync(), Err(limit(20)));
    assert_eq!(script.calls(LibraryCall::LikedTracks), 3);

    world.clock.advance(Duration::from_secs(20));
    assert_eq!(world.sync(), Ok(()));
    assert_eq!(script.calls(LibraryCall::LikedTracks), 4);
    assert_eq!(script.calls(LibraryCall::Playlists), 2);
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
}

#[test]
fn a_sync_cut_by_the_network_resumes_at_the_next_one() {
    let world = furnished();
    world.remote.script.fail_once(LibraryCall::LikedTracks, PortError::Offline);
    assert_eq!(world.sync(), Err(PortError::Offline));
    assert_eq!(world.sync(), Ok(()));
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(world.remote.script.calls(LibraryCall::Albums), 2);
}

#[test]
fn a_listing_the_service_refuses_does_not_hide_the_others() {
    let world = furnished();
    world.remote.script.fail(LibraryCall::Playlists, PortError::Forbidden);
    assert_eq!(world.sync(), Err(PortError::Forbidden));
    assert_eq!(world.library.liked_tracks().unwrap().len(), 5);
    assert_eq!(world.library.albums().unwrap().len(), 3);
}

#[test]
fn a_listing_is_replaced_at_once_when_it_is_complete() {
    let world = synced();
    world.remote.set_liked(sample::tracks("v w x y z"));
    let (seen, library) = (Received::default(), Arc::clone(&world.library));
    let record = seen.once();
    world.remote.script.during(LibraryCall::LikedTracks, || {});
    world.remote.script.during(LibraryCall::LikedTracks, move || {
        record(library.liked_tracks().unwrap());
    });
    world.sync().unwrap();
    assert_eq!(seen.only(), sample::tracks("a b c d e"));
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("v w x y z"));
}

/// Changes the liked tracks from another device while one of their pages travels.
fn shifted_during_page(
    page: usize,
    change: impl FnOnce(&dyn RemoteLibrary) + Send + 'static,
) -> World {
    let world = furnished();
    for _ in 1..page {
        world.remote.script.during(LibraryCall::LikedTracks, || {});
    }
    let remote = Arc::clone(&world.remote);
    world.remote.script.during(LibraryCall::LikedTracks, move || change(remote.as_ref()));
    world.sync().unwrap();
    world
}

#[test]
fn a_track_added_elsewhere_during_the_sync_duplicates_nothing() {
    let world = shifted_during_page(1, |remote| remote.add(&[uri("track:new")]).unwrap());
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    world.sync().unwrap();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("new a b c d e"));
}

#[test]
fn a_track_missed_because_of_a_removal_during_the_sync_comes_back_at_the_next_one() {
    for (page, removed, expected) in [(1, "track:b", "a c d e"), (2, "track:d", "a b c e")] {
        let world =
            shifted_during_page(page, move |remote| remote.remove(&[uri(removed)]).unwrap());
        world.sync().unwrap();
        // When the first page is intact, only the changed total tells that something was missed.
        assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks(expected), "{removed}");
    }
}

proptest! {
    #[test]
    fn a_sync_copies_every_item_once_whatever_the_page_size(
        count in 0usize..40,
        page_size in 1usize..15,
    ) {
        let world = World::new();
        world.remote.set_page_size(page_size);
        world.remote.set_liked(many_tracks(count));
        prop_assert_eq!(world.sync(), Ok(()));
        prop_assert_eq!(world.library.liked_tracks().unwrap(), many_tracks(count));
    }

    /// Any sequence of remote changes ends up copied, early stop included.
    #[test]
    fn the_copy_always_converges(changes in proptest::collection::vec((0usize..8, any::<bool>()), 0..12)) {
        let world = World::new();
        world.remote.set_page_size(3);
        world.remote.set_liked(many_tracks(6));
        for (track, liked) in changes {
            let uris = [uri(&format!("track:t{track}"))];
            if liked { world.remote.add(&uris) } else { world.remote.remove(&uris) }.unwrap();
            world.sync().unwrap();
            prop_assert_eq!(world.library.liked_tracks().unwrap(), world.remote.liked());
        }
    }
}

// --- Changing ----------------------------------------------------------------------------------

#[test]
fn a_like_shows_at_once_and_reaches_the_service() {
    let world = synced();
    world.library.add(sample::track("new"));
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("new a b c d e"));
    assert_eq!(world.changes(), [LibraryKind::LikedTracks]);
    assert!(!world.remote.holds(&uri("track:new")));
    world.jobs.run_all();
    assert!(world.remote.holds(&uri("track:new")));
    assert_eq!(world.events.take(), []);
}

#[test]
fn every_kind_of_item_can_be_added_and_removed() {
    let world = World::new();
    let items: [MediaItem; 4] = [
        sample::track("a").into(),
        sample::album("b").into(),
        sample::artist("c").into(),
        sample::playlist("d").into(),
    ];
    let uris = items.each_ref().map(MediaItem::uri);
    for item in items.clone() {
        world.library.add(item);
    }
    world.jobs.run_all();
    assert_eq!(world.library.liked(&uris).unwrap(), [true; 4]);
    assert_eq!(world.remote.contains(&uris).unwrap(), [true; 4]);
    for item in items {
        world.library.remove(item);
    }
    world.jobs.run_all();
    assert!(world.cache.is_empty());
    assert_eq!(world.remote.contains(&uris).unwrap(), [false; 4]);
}

#[test]
fn a_refused_like_is_undone_with_a_notice() {
    let world = synced();
    world.remote.script.fail(LibraryCall::Add, PortError::Offline);
    world.library.add(sample::track("new"));
    world.events.take();
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(world.notices(), [failed(PortError::Offline)]);
}

#[test]
fn a_refused_removal_puts_the_item_back_where_it_stood() {
    let world = synced();
    world.remote.script.fail(LibraryCall::Remove, PortError::Forbidden);
    world.library.remove(sample::track("c"));
    world.library.remove(sample::playlist("k"));
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b d e"));
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(world.library.playlists().unwrap(), ["j", "k", "l"].map(sample::playlist));
    assert_eq!(world.notices(), [failed(PortError::Forbidden), failed(PortError::Forbidden)]);
}

#[test]
fn adding_what_is_already_there_changes_nothing() {
    let world = synced();
    world.library.add(sample::track("c"));
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(world.events.take(), []);
}

#[test]
fn the_last_of_two_quick_toggles_wins_even_when_the_local_copy_was_outdated() {
    let world = synced();
    // Liked on another device, not known here yet.
    world.remote.add(&[uri("track:new")]).unwrap();
    world.library.add(sample::track("new"));
    world.library.remove(sample::track("new"));
    world.jobs.run_all();
    assert_eq!(world.library.liked(&[uri("track:new")]), Ok(vec![false]));
    assert!(!world.remote.holds(&uri("track:new")));
}

#[test]
fn a_toggle_during_the_request_of_the_previous_one_wins() {
    let world = synced();
    let library = Arc::clone(&world.library);
    world.remote.script.during(LibraryCall::Add, move || library.remove(sample::track("new")));
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert_eq!(world.library.liked(&[uri("track:new")]), Ok(vec![false]));
    assert!(!world.remote.holds(&uri("track:new")));
}

#[test]
fn a_failure_goes_back_to_what_the_service_last_accepted() {
    let world = synced();
    let library = Arc::clone(&world.library);
    world.remote.script.during(LibraryCall::Add, move || library.remove(sample::track("new")));
    world.remote.script.fail(LibraryCall::Remove, PortError::Offline);
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert!(world.remote.holds(&uri("track:new")));
    assert_eq!(world.library.liked(&[uri("track:new")]), Ok(vec![true]));
    assert_eq!(world.notices(), [failed(PortError::Offline)]);
}

#[test]
fn a_failure_the_user_already_made_up_for_is_not_reported() {
    let world = synced();
    let library = Arc::clone(&world.library);
    for call in [LibraryCall::Add, LibraryCall::Remove] {
        world.remote.script.fail(call, PortError::Offline);
    }
    world.remote.script.during(LibraryCall::Add, move || library.remove(sample::track("new")));
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("a b c d e"));
    assert_eq!(world.notices(), []);
}

#[test]
fn liked_answers_with_the_latest_wish_before_the_service_does() {
    let world = synced();
    world.library.add(sample::track("new"));
    world.library.remove(sample::track("a"));
    let uris = ["track:new", "track:a", "track:b", "track:unknown"].map(uri);
    assert_eq!(world.library.liked(&uris), Ok(vec![true, false, true, false]));
}

#[test]
fn a_like_survives_a_broken_local_copy_on_the_service() {
    let world = synced();
    world.cache.fail_with(Some(PortError::Storage("disk full".into())));
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert!(world.remote.holds(&uri("track:new")));
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Set { track: usize, liked: bool },
    RunOneJob,
    Sync,
    FailNextCall,
}

fn steps(with_failures: bool) -> impl Strategy<Value = Vec<Step>> {
    let set = (0usize..3, any::<bool>()).prop_map(|(track, liked)| Step::Set { track, liked });
    let last = if with_failures { Step::FailNextCall } else { Step::Sync };
    let step =
        prop_oneof![4 => set, 2 => Just(Step::RunOneJob), 1 => Just(Step::Sync), 1 => Just(last)];
    proptest::collection::vec(step, 0..25)
}

fn play(world: &World, steps: &[Step]) {
    for step in steps {
        match *step {
            Step::Set { track, liked: true } => {
                world.library.add(sample::track(&format!("t{track}")));
            }
            Step::Set { track, liked: false } => {
                world.library.remove(sample::track(&format!("t{track}")));
            }
            Step::RunOneJob => {
                world.jobs.run_one();
            }
            Step::Sync => world.library.sync(|_: PortResult<()>| {}),
            Step::FailNextCall => {
                world.remote.script.fail_once(LibraryCall::Add, PortError::Offline);
                world.remote.script.fail_once(LibraryCall::Remove, PortError::Offline);
            }
        }
    }
    world.jobs.run_all();
}

fn sorted(tracks: &[Track]) -> Vec<&str> {
    let mut ids = ids(tracks);
    ids.sort_unstable();
    ids
}

proptest! {
    #[test]
    fn any_sequence_of_toggles_ends_in_the_last_wish_on_both_sides(steps in steps(false)) {
        let world = World::new();
        world.remote.set_liked(many_tracks(2));
        world.sync().unwrap();
        play(&world, &steps);
        let mut wishes = [true, true, false];
        for step in &steps {
            if let Step::Set { track, liked } = *step {
                wishes[track] = liked;
            }
        }
        let uris = [0, 1, 2].map(|track| uri(&format!("track:t{track}")));
        prop_assert_eq!(world.library.liked(&uris).unwrap(), wishes);
        prop_assert_eq!(world.remote.contains(&uris).unwrap(), wishes);
        prop_assert!(!world.library.is_syncing());
    }

    #[test]
    fn both_sides_agree_whatever_fails(steps in steps(true)) {
        let world = World::new();
        world.remote.set_liked(many_tracks(2));
        world.sync().unwrap();
        play(&world, &steps);
        let (local, remote) = (world.library.liked_tracks().unwrap(), world.remote.liked());
        prop_assert_eq!(sorted(&local), sorted(&remote));
    }
}

#[test]
fn both_sides_agree_when_everything_happens_at_once() {
    let world = World::new();
    world.remote.set_page_size(2);
    world.remote.set_liked(many_tracks(5));
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if !world.jobs.run_one() {
                        thread::yield_now();
                    }
                }
            });
        }
        for round in 0..200 {
            let track = sample::track(&format!("t{}", round % 7));
            if round % 3 == 0 {
                world.library.remove(track);
            } else {
                world.library.add(track);
            }
            if round % 20 == 0 {
                world.library.sync(|_| {});
            }
        }
        done.store(true, Ordering::SeqCst);
    });
    world.jobs.run_all();
    let (local, remote) = (world.library.liked_tracks().unwrap(), world.remote.liked());
    assert_eq!(sorted(&local), sorted(&remote));
}

#[test]
fn listeners_can_call_the_library_back() {
    let world = World::new();
    let slot = Arc::new(OnceLock::<Arc<Library>>::new());
    let (listener, seen) = (Arc::clone(&slot), Received::default());
    let record = seen.sink();
    let library = Library::new(LibraryPorts {
        remote: world.remote.clone(),
        cache: world.cache.clone(),
        clock: world.clock.clone(),
        jobs: world.jobs(),
        events: Arc::new(move |_| {
            record(listener.get().unwrap().liked(&[uri("track:a")]).unwrap());
        }),
    });
    slot.set(library.clone()).unwrap();
    world.remote.script.fail(LibraryCall::Add, PortError::Offline);
    library.add(sample::track("a"));
    world.jobs.run_all();
    assert_eq!(seen.take(), [[true], [false], [false]]);
}

// --- Changing while synchronizing --------------------------------------------------------------

#[test]
fn toggles_made_while_pages_travel_are_not_lost() {
    let world = synced();
    world.remote.add(&[uri("track:other")]).unwrap();
    let library = Arc::clone(&world.library);
    world.remote.script.during(LibraryCall::LikedTracks, move || {
        library.add(sample::track("mine"));
        library.remove(sample::track("e"));
    });
    world.library.sync(|_| {});
    world.jobs.run_one();
    let expected = sample::tracks("mine other a b c d");
    assert_eq!(world.library.liked_tracks().unwrap(), expected);
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), expected);
    world.sync().unwrap();
    assert_eq!(world.library.liked_tracks().unwrap(), world.remote.liked());
}

#[test]
fn a_playlist_removed_during_a_sync_does_not_come_back_with_a_new_description() {
    let world = synced();
    let library = Arc::clone(&world.library);
    world.remote.script.during(LibraryCall::Playlists, move || {
        library.remove(sample::playlist("k"));
        library.playlist_changed(Playlist { name: "New".into(), ..sample::playlist("k") });
    });
    world.library.sync(|_| {});
    world.jobs.run_one();
    assert_eq!(world.library.playlists().unwrap(), ["j", "l"].map(sample::playlist));
}

#[test]
fn a_wish_not_sent_yet_survives_a_whole_sync() {
    let world = synced();
    let seen = Received::default();
    let (library, jobs, record) = (world.library.clone(), world.jobs.clone(), seen.once());
    // The service just accepted the like when the user takes it back, and a sync overtakes.
    world.remote.script.during(LibraryCall::Add, move || {
        library.remove(sample::track("new"));
        library.sync(|_| {});
        jobs.run_one();
        record(library.liked_tracks().unwrap());
    });
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert_eq!(seen.only(), sample::tracks("a b c d e"));
    assert_eq!(world.remote.liked(), sample::tracks("a b c d e"));
}

// --- Signing out -------------------------------------------------------------------------------

#[test]
fn clearing_forgets_everything_and_tells_it() {
    let world = synced();
    world.library.clear();
    assert!(world.cache.is_empty());
    assert_eq!(world.changes().len(), 4);
}

#[test]
fn nothing_started_before_clearing_writes_afterwards() {
    // The last page of a listing, or one with others after it.
    for page_size in [2, 50] {
        let world = furnished();
        world.remote.set_page_size(page_size);
        let library = Arc::clone(&world.library);
        world.remote.script.during(LibraryCall::LikedTracks, move || library.clear());
        assert_eq!(world.sync(), Err(PortError::Unauthorized));
        assert!(world.cache.is_empty());
        assert!(!world.library.is_syncing());
        assert_eq!(world.remote.script.calls(LibraryCall::LikedTracks), 1);
    }
}

#[test]
fn the_answer_to_the_previous_account_does_not_settle_the_wish_of_the_next_one() {
    let world = synced();
    let library = Arc::clone(&world.library);
    world.remote.script.fail_once(LibraryCall::Add, PortError::Unauthorized);
    world.remote.script.during(LibraryCall::Add, move || {
        library.clear();
        library.add(sample::track("new"));
    });
    world.library.add(sample::track("new"));
    world.jobs.run_all();
    assert_eq!(world.library.liked_tracks().unwrap(), sample::tracks("new"));
    assert!(world.remote.holds(&uri("track:new")));
    assert_eq!(world.notices(), []);
}

#[test]
fn a_like_not_sent_yet_never_reaches_the_next_account() {
    let world = synced();
    world.library.add(sample::track("new"));
    world.library.clear();
    world.jobs.run_all();
    assert!(!world.remote.holds(&uri("track:new")));
    assert!(world.cache.is_empty());
}
