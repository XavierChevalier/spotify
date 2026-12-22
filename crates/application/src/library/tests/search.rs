use std::{collections::HashSet, sync::Arc};

use proptest::prelude::*;
use sillon_domain::{Album, Artist, Track, normalize};

use super::{Received, World, ids};
use crate::{
    library::{MediaItem, Search, SearchPorts, SearchSink, SearchStatus, SearchView},
    ports::{PortError, SearchResults},
    testing::{CatalogCall, sample},
};

impl World {
    fn search(&self) -> Arc<Search> {
        Search::new(SearchPorts {
            catalog: self.catalog.clone(),
            library: self.library.clone(),
            state: self.state.clone(),
            jobs: self.jobs(),
        })
    }

    /// Everything delivered for one query once the service answered.
    fn find(&self, search: &Arc<Search>, text: &str) -> Vec<SearchView> {
        let screen = Received::default();
        search.search(text, screen.sink());
        self.jobs.run_all();
        screen.take()
    }
}

fn track(id: &str, title: &str) -> Track {
    Track { title: title.into(), ..sample::track(id) }
}

fn artist(id: &str, name: &str) -> Artist {
    Artist { name: name.into(), ..sample::artist(id) }
}

fn album(id: &str, title: &str) -> Album {
    Album { title: title.into(), ..sample::album(id) }
}

fn of_tracks(tracks: Vec<Track>) -> SearchResults {
    SearchResults { tracks, ..SearchResults::default() }
}

const MORE: SearchStatus = SearchStatus::Ready { has_more: true };
const COMPLETE: SearchStatus = SearchStatus::Ready { has_more: false };

#[test]
fn the_library_answers_at_once_and_the_service_completes() {
    let world = World::new();
    world.library.add(track("mine", "Blue River"));
    world.jobs.run_all();
    world.catalog.add_track(track("theirs", "Blue Riverside"));
    let (search, screen) = (world.search(), Received::default());
    search.search(" blue river ", screen.sink());
    let first = screen.only();
    assert_eq!((&*first.query, &first.status), ("blue river", &SearchStatus::Loading));
    assert_eq!(ids(&first.results.tracks), ["mine"]);
    assert_eq!(first.best, Some(track("mine", "Blue River").into()));
    world.jobs.run_all();
    let second = screen.only();
    assert_eq!(second.status, MORE);
    assert_eq!(ids(&second.results.tracks), ["mine", "theirs"]);
}

#[test]
fn results_are_ranked_by_match_then_library_then_popularity_without_duplicates() {
    let world = World::new();
    for (id, title) in [("mine3", "River Blue"), ("mine2", "Blue River"), ("mine", "Blue River")] {
        world.library.add(track(id, title));
    }
    world.jobs.run_all();
    let mut by_artist = track("credits", "Something Else");
    by_artist.artists[0].name = "Blue River Band".into();
    world.catalog.answer_search(
        "blue river",
        of_tracks(vec![
            track("popular", "Blue River"),
            track("unrelated", "Lyrics Only"),
            by_artist,
            track("prefix", "Blue River (Live)"),
            track("mine", "Blue River"),
            track("exact", "Blue River"),
            track("popular", "Blue River"),
        ]),
    );
    let views = world.find(&world.search(), "Blue River");
    assert_eq!(
        ids(&views[1].results.tracks),
        ["mine", "mine2", "popular", "exact", "prefix", "mine3", "credits", "unrelated"]
    );
}

#[test]
fn the_best_result_is_the_closest_name_whatever_its_kind() {
    let everything = |artists: Vec<Artist>, tracks: Vec<Track>, albums: Vec<Album>| SearchResults {
        tracks,
        artists,
        albums,
        ..SearchResults::default()
    };
    let cases: [(SearchResults, Option<MediaItem>); 5] = [
        (
            everything(vec![artist("a", "Nordlys")], vec![track("t", "Nordlys")], vec![]),
            Some(artist("a", "Nordlys").into()),
        ),
        (
            everything(vec![artist("a", "Nordlys Trio")], vec![], vec![album("b", "Nordlys")]),
            Some(album("b", "Nordlys").into()),
        ),
        (
            // Namesakes the service ranks low do not hide a popular track.
            everything(
                vec![artist("a", "Someone"), artist("b", "Nordlys")],
                vec![track("t", "Nordlys")],
                vec![],
            ),
            Some(track("t", "Nordlys").into()),
        ),
        (
            // Words from a song: nothing bears that name.
            everything(vec![artist("a", "Someone")], vec![track("t", "Untitled")], vec![]),
            Some(track("t", "Untitled").into()),
        ),
        (SearchResults::default(), None),
    ];
    for (answer, expected) in cases {
        let world = World::new();
        world.catalog.answer_search("nordlys", answer);
        let views = world.find(&world.search(), "nordlys");
        assert_eq!(views[1].best, expected);
    }
}

#[test]
fn an_empty_query_ends_the_search() {
    let world = World::new();
    let (search, screen) = (world.search(), Received::default());
    search.search("blue", screen.sink());
    screen.take();
    search.search("  ... ", screen.sink());
    world.jobs.run_all();
    search.more();
    assert_eq!(screen.take(), []);
    assert_eq!(world.catalog.script.calls(CatalogCall::Search), 0);
}

#[test]
fn only_the_last_query_typed_reaches_the_service() {
    let world = World::new();
    world.catalog.add_track(track("t", "Blue"));
    let (search, screen) = (world.search(), Received::default());
    for text in ["b", "bl", "blu", "blue"] {
        search.search(text, screen.sink());
    }
    world.jobs.run_all();
    assert_eq!(world.catalog.script.calls(CatalogCall::Search), 1);
    let queries: Vec<_> = screen.take().iter().map(|view| view.query.to_string()).collect();
    assert_eq!(queries, ["b", "bl", "blu", "blue", "blue"]);
}

#[test]
fn an_answer_that_comes_after_another_query_is_dropped() {
    let world = World::new();
    world.catalog.add_track(track("t", "Blue"));
    let (search, late, screen) = (world.search(), Received::default(), Received::default());
    let (again, sink) = (search.clone(), screen.sink());
    world.catalog.script.during(CatalogCall::Search, move || again.search("red", sink));
    search.search("blue", late.sink());
    late.take();
    world.jobs.run_all();
    assert_eq!(late.take(), []);
    for view in screen.take() {
        assert_eq!((&*view.query, view.results), ("red", SearchResults::default()));
    }
}

#[test]
fn typing_a_space_or_an_accent_does_not_ask_again() {
    let world = World::new();
    world.catalog.add_track(track("t", "Été"));
    let search = world.search();
    world.find(&search, "ete");
    let views = world.find(&search, "Été ");
    assert_eq!(world.catalog.script.calls(CatalogCall::Search), 1);
    assert_eq!(views.len(), 1);
    assert_eq!((&*views[0].query, ids(&views[0].results.tracks)), ("Été", vec!["t"]));
}

#[test]
fn a_failure_keeps_the_local_results_and_can_be_retried() {
    let world = World::new();
    world.library.add(track("mine", "Blue"));
    world.jobs.run_all();
    world.catalog.add_track(track("theirs", "Blue Sky"));
    world.catalog.script.fail_once(CatalogCall::Search, PortError::Offline);
    let (search, screen) = (world.search(), Received::default());
    search.search("blue", screen.sink());
    world.jobs.run_all();
    let failed = screen.take().remove(1);
    assert_eq!(failed.status, SearchStatus::Failed(PortError::Offline));
    assert_eq!(ids(&failed.results.tracks), ["mine"]);
    search.more();
    assert_eq!(screen.only().status, SearchStatus::Loading);
    world.jobs.run_all();
    assert_eq!(ids(&screen.only().results.tracks), ["mine", "theirs"]);
}

#[test]
fn a_broken_local_copy_does_not_prevent_searching() {
    let world = World::new();
    world.catalog.add_track(track("t", "Blue"));
    world.cache.fail_with(Some(PortError::Storage("corrupted".into())));
    let views = world.find(&world.search(), "blue");
    assert_eq!(ids(&views[1].results.tracks), ["t"]);
}

#[test]
fn a_page_already_requested_is_not_requested_twice() {
    let world = World::new();
    world.catalog.add_track(track("t", "Blue"));
    let search = world.search();
    let sink: SearchSink = Arc::new(|_| {});
    search.search("blue", sink);
    search.more();
    search.more();
    world.jobs.run_all();
    assert_eq!(world.catalog.script.calls(CatalogCall::Search), 1);
}

proptest! {
    #[test]
    fn paging_returns_every_item_once_without_moving_the_previous_ones(
        remote in 0usize..35,
        local in proptest::collection::hash_set(0usize..40, 0..8),
    ) {
        let world = World::new();
        for i in &local {
            world.library.add(track(&format!("t{i}"), &format!("Blue {i}")));
        }
        world.jobs.run_all();
        for i in 0..remote {
            world.catalog.add_track(track(&format!("t{i}"), &format!("Blue {i}")));
        }
        let (search, screen) = (world.search(), Received::<SearchView>::default());
        search.search("blue", screen.sink());
        world.jobs.run_all();
        let mut shown = screen.take().remove(1);
        while shown.status != COMPLETE {
            search.more();
            world.jobs.run_all();
            let next = screen.take().remove(1);
            let before = ids(&shown.results.tracks);
            prop_assert_eq!(&ids(&next.results.tracks)[..before.len()], &before[..]);
            shown = next;
        }
        let found: Vec<_> = shown.results.tracks.iter().map(|track| track.id.to_string()).collect();
        let distinct: HashSet<_> = found.iter().cloned().collect();
        let expected: HashSet<_> =
            (0..remote).chain(local).map(|i| format!("t{i}")).collect();
        prop_assert_eq!(found.len(), distinct.len());
        prop_assert_eq!(distinct, expected);
    }
}

// --- Recent searches ---------------------------------------------------------------------------

#[test]
fn recent_searches_are_kept_latest_first_without_repeats() {
    let world = World::new();
    let search = world.search();
    for text in ["Été", "blue", " ete ", "...", ""] {
        search.remember(text);
    }
    assert_eq!(search.recent(), ["ete", "blue"]);
    assert_eq!(world.search().recent(), ["ete", "blue"], "they survive a restart");
}

#[test]
fn recent_searches_are_limited_to_twelve() {
    let search = World::new().search();
    (0..20).for_each(|i| search.remember(&i.to_string()));
    let expected: Vec<_> = (8..20).rev().map(|i| i.to_string()).collect();
    assert_eq!(search.recent(), expected);
}

#[test]
fn recent_searches_can_be_removed() {
    let search = World::new().search();
    for text in ["a", "b", "c"] {
        search.remember(text);
    }
    search.forget("B");
    assert_eq!(search.recent(), ["c", "a"]);
    search.forget_all();
    assert_eq!(search.recent(), [""; 0]);
}

proptest! {
    #[test]
    fn recent_searches_never_repeat_nor_overflow(texts in proptest::collection::vec("[a-cé ]{0,3}", 0..40)) {
        let search = World::new().search();
        for text in &texts {
            search.remember(text);
        }
        let recent = search.recent();
        let distinct: HashSet<_> = recent.iter().map(|text| normalize(text)).collect();
        prop_assert_eq!(distinct.len(), recent.len());
        prop_assert!(recent.len() <= 12);
        let last = texts.iter().rev().find(|text| !normalize(text).is_empty());
        prop_assert_eq!(recent.first().map(String::as_str), last.map(|text| text.trim()));
    }
}
