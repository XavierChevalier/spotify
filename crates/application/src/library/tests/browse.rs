use std::{sync::Arc, time::Duration};

use sillon_domain::{Lyrics, Playlist, Track};

use super::{Received, World, ids};
use crate::{
    library::{ArtistPage, Browse, BrowsePorts, PlaylistEdit},
    ports::{AlbumDetail, ArtistDetail, PageCache, PlaylistDetail, PortError, PortResult},
    testing::{CatalogCall, FakeClock, LibraryCall, sample},
};

const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

impl World {
    fn browse(&self) -> Arc<Browse> {
        Browse::new(BrowsePorts {
            catalog: self.catalog.clone(),
            insights: self.catalog.clone(),
            lyrics: self.catalog.clone(),
            hidden_playlists: Some(self.catalog.clone()),
            library: self.library.clone(),
            pages: self.pages.clone(),
            jobs: self.jobs(),
        })
    }

    fn publish_album(&self, tracks: &str) -> AlbumDetail {
        let detail = AlbumDetail { album: sample::album("one"), tracks: sample::tracks(tracks) };
        self.catalog.add_album(detail.clone());
        detail
    }

    fn publish_playlist(&self, snapshot: &str, tracks: Option<&str>) -> PlaylistDetail {
        let playlist = Playlist { snapshot: snapshot.into(), ..sample::playlist("mix") };
        let detail = PlaylistDetail { playlist, tracks: tracks.map(sample::tracks) };
        self.catalog.add_playlist(detail.clone());
        detail
    }
}

/// Everything delivered for one request once the service answered.
fn open<T: Send + 'static>(
    world: &World,
    ask: impl FnOnce(super::super::Delivery<T>),
) -> Vec<PortResult<T>> {
    let screen = Received::default();
    ask(screen.sink());
    world.jobs.run_all();
    screen.take()
}

// --- Stale while revalidate --------------------------------------------------------------------

#[test]
fn a_page_seen_before_shows_before_any_request() {
    let (world, screen) = (World::new(), Received::default());
    let browse = world.browse();
    let old = world.publish_album("a");
    browse.album(&"one".into(), screen.sink());
    assert_eq!(screen.take(), [], "nothing is known the first time");
    world.jobs.run_all();
    assert_eq!(screen.take(), [Ok(old.clone())]);

    world.clock.advance(8 * DAY);
    let new = world.publish_album("a b");
    browse.album(&"one".into(), screen.sink());
    assert_eq!(screen.take(), [Ok(old)]);
    world.jobs.run_all();
    assert_eq!(screen.take(), [Ok(new)]);
}

#[test]
fn a_refresh_that_brings_nothing_new_delivers_nothing() {
    let world = World::new();
    let browse = world.browse();
    let page = world.publish_album("a");
    open(&world, |deliver| browse.album(&"one".into(), deliver));
    world.clock.advance(8 * DAY);
    assert_eq!(open(&world, |deliver| browse.album(&"one".into(), deliver)), [Ok(page.clone())]);
    // The page is fresh again, though.
    world.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    let calls = world.catalog.script.calls(CatalogCall::Album);
    assert_eq!(open(&world, |deliver| browse.album(&"one".into(), deliver)), [Ok(page)]);
    assert_eq!(world.catalog.script.calls(CatalogCall::Album), calls);
}

type Ask = fn(&Arc<Browse>);

/// What can be asked for, and how long the answer stays fresh.
fn kinds() -> [(CatalogCall, Duration, Ask); 5] {
    [
        (CatalogCall::Album, 7 * DAY, |b| b.album(&"one".into(), Arc::new(|_| {}))),
        (CatalogCall::Artist, DAY, |b| b.artist(&"ana".into(), Arc::new(|_| {}))),
        (CatalogCall::Playlist, 5 * MINUTE, |b| b.playlist(&"mix".into(), Arc::new(|_| {}))),
        (CatalogCall::Lyrics, 30 * DAY, |b| b.lyrics(&"sung".into(), Arc::new(|_| {}))),
        (CatalogCall::Lyrics, DAY, |b| b.lyrics(&"instrumental".into(), Arc::new(|_| {}))),
    ]
}

fn world_with_every_kind() -> (World, Arc<Browse>) {
    let world = World::new();
    world.publish_album("a");
    world.publish_playlist("1", Some("a"));
    world.catalog.add_artist(ArtistDetail { artist: sample::artist("ana"), albums: vec![] });
    world.catalog.add_lyrics("sung".into(), Lyrics::unsynced(["la"], "test"));
    let browse = world.browse();
    (world, browse)
}

#[test]
fn each_kind_of_page_stays_fresh_for_its_own_time() {
    for (call, limit, ask) in kinds() {
        let (world, browse) = world_with_every_kind();
        let calls_after = |wait: Duration| {
            world.clock.advance(wait);
            ask(&browse);
            world.jobs.run_all();
            world.catalog.script.calls(call)
        };
        assert_eq!(calls_after(Duration::ZERO), 1, "{call:?}");
        assert_eq!(calls_after(limit.saturating_sub(MINUTE)), 1, "{call:?} is still fresh");
        assert_eq!(calls_after(MINUTE), 2, "{call:?} is stale");
    }
}

#[test]
fn a_fresh_page_is_fetched_again_when_the_user_insists() {
    for (call, _, ask) in kinds() {
        let (world, browse) = world_with_every_kind();
        for browse in [&browse, &browse, &browse.insisting(Arc::new(|_| {}))] {
            ask(browse);
            world.jobs.run_all();
        }
        assert_eq!(world.catalog.script.calls(call), 2, "{call:?}");
    }
}

#[test]
fn the_user_who_insists_learns_how_it_ended() {
    for (call, _, ask) in kinds() {
        let (world, browse) = world_with_every_kind();
        ask(&browse);
        world.jobs.run_all();

        let ending = Received::default();
        let insist = || {
            ask(&browse.insisting(ending.sink()));
            assert_eq!(ending.take(), [], "{call:?}: the service has not answered yet");
            world.jobs.run_all();
            ending.only()
        };
        assert_eq!(insist(), Ok(()), "{call:?}: nothing new is an answer too");
        world.catalog.script.fail_once(call, PortError::Offline);
        assert_eq!(insist(), Err(PortError::Offline), "{call:?}");
        assert_eq!(insist(), Ok(()), "{call:?}");
    }
}

#[test]
fn a_page_stays_as_it_is_when_the_user_insists_in_vain() {
    let world = World::new();
    let browse = world.browse();
    let old = world.publish_album("a");
    open(&world, |deliver| browse.album(&"one".into(), deliver));

    let ending = Received::default();
    let insist = || {
        let browse = browse.insisting(ending.sink());
        open(&world, |deliver| browse.album(&"one".into(), deliver))
    };
    assert_eq!(insist(), [Ok(old.clone())], "the same content is not delivered twice");
    let new = world.publish_album("a b");
    world.catalog.script.fail_once(CatalogCall::Album, PortError::Offline);
    assert_eq!(insist(), [Ok(old.clone())]);
    assert_eq!(insist(), [Ok(old), Ok(new)]);
}

#[test]
fn a_part_that_could_not_be_refreshed_is_told_to_the_user_who_insists() {
    for (error, ended) in [
        (PortError::Offline, Err(PortError::Offline)),
        // It will never come: trying again is of no use.
        (PortError::Unsupported, Ok(())),
    ] {
        let (world, browse) = world_with_every_kind();
        open(&world, |deliver| browse.artist(&"ana".into(), deliver));
        world.catalog.script.fail(CatalogCall::RelatedArtists, error);
        let ending = Received::default();
        open(&world, |deliver| {
            browse.insisting(ending.sink()).artist(&"ana".into(), deliver);
        });
        assert_eq!(ending.only(), ended);
    }
}

#[test]
fn an_error_is_only_delivered_when_there_is_nothing_to_show() {
    let world = World::new();
    let browse = world.browse();
    let page = world.publish_album("a");
    world.catalog.script.fail_once(CatalogCall::Album, PortError::Offline);
    let ask = || open(&world, |deliver| browse.album(&"one".into(), deliver));
    assert_eq!(ask(), [Err(PortError::Offline)]);
    assert_eq!(ask(), [Ok(page.clone())]);
    world.clock.advance(8 * DAY);
    world.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    assert_eq!(ask(), [Ok(page)]);
}

#[test]
fn requests_for_the_same_page_share_one_fetch() {
    let world = World::new();
    let browse = world.browse();
    let page = world.publish_album("a");
    let (first, second, during) = (Received::default(), Received::default(), Received::default());
    let (again, sink) = (browse.clone(), during.sink());
    world.catalog.script.during(CatalogCall::Album, move || again.album(&"one".into(), sink));
    browse.album(&"one".into(), first.sink());
    browse.album(&"one".into(), second.sink());
    world.jobs.run_all();
    for screen in [first, second, during] {
        assert_eq!(screen.take(), [Ok(page.clone())]);
    }
    assert_eq!(world.catalog.script.calls(CatalogCall::Album), 1);
}

#[test]
fn a_page_kept_in_an_unknown_format_is_fetched_again() {
    let world = World::new();
    let browse = world.browse();
    let page = world.publish_album("a");
    world.page_cache.put("album:one", "{\"old\":true}", FakeClock::EPOCH_MS).unwrap();
    assert_eq!(open(&world, |deliver| browse.album(&"one".into(), deliver)), [Ok(page)]);
}

#[test]
fn pages_open_without_a_working_cache() {
    let world = World::new();
    let browse = world.browse();
    let page = world.publish_album("a");
    world.page_cache.fail_with(Some(PortError::Storage("corrupted".into())));
    assert_eq!(open(&world, |deliver| browse.album(&"one".into(), deliver)), [Ok(page)]);
}

#[test]
fn a_page_that_arrives_after_signing_out_is_not_kept() {
    let world = World::new();
    let browse = world.browse();
    world.publish_album("a");
    let pages = world.pages.clone();
    world.catalog.script.during(CatalogCall::Album, move || pages.clear());
    open(&world, |deliver| browse.album(&"one".into(), deliver));
    assert_eq!(world.page_cache.keys(), [""; 0]);
}

// --- Artists -----------------------------------------------------------------------------------

fn track_by(id: &str, artist: &str) -> Track {
    let mut track = sample::track(id);
    track.artists[0].id = artist.into();
    track.artists[0].name = "Ana".into();
    track
}

fn world_with_artist() -> (World, Arc<Browse>) {
    let world = World::new();
    let mut artist = sample::artist("ana");
    artist.name = "Ana".into();
    world.catalog.add_artist(ArtistDetail { artist, albums: vec![sample::album("one")] });
    let browse = world.browse();
    (world, browse)
}

fn open_artist(world: &World, browse: &Arc<Browse>) -> ArtistPage {
    let mut pages = open(world, |deliver| browse.artist(&"ana".into(), deliver));
    assert_eq!(pages.len(), 1);
    pages.remove(0).unwrap()
}

#[test]
fn an_artist_page_uses_the_insights_when_they_exist() {
    let (world, browse) = world_with_artist();
    let related = vec![sample::artist("bo")];
    world.catalog.add_insights("ana".into(), sample::tracks("hit"), related.clone());
    let page = open_artist(&world, &browse);
    assert_eq!(ids(&page.popular), ["hit"]);
    assert_eq!(page.related, related);
    assert_eq!(page.albums, [sample::album("one")]);
}

#[test]
fn popular_tracks_come_from_the_search_otherwise_without_namesakes() {
    let (world, browse) = world_with_artist();
    for i in 0..9 {
        world.catalog.add_track(track_by(&format!("tribute{i}"), "namesake"));
    }
    for id in ["hit", "other", "hit"] {
        world.catalog.add_track(track_by(id, "ana"));
    }
    let page = open_artist(&world, &browse);
    assert_eq!(ids(&page.popular), ["hit", "other"], "the second one is on the next page");
    assert_eq!(page.related, []);
}

#[test]
fn an_artist_page_lacking_a_part_for_a_moment_is_shown_but_not_kept() {
    let (world, browse) = world_with_artist();
    world.catalog.add_track(track_by("hit", "ana"));
    let limited = PortError::RateLimited { retry_after: MINUTE };
    world.catalog.script.fail_once(CatalogCall::Search, limited.clone());
    assert_eq!(open_artist(&world, &browse).popular, []);
    let complete = open_artist(&world, &browse);
    assert_eq!(ids(&complete.popular), ["hit"]);

    // And it does not replace a complete page.
    world.clock.advance(2 * DAY);
    world.catalog.script.fail_once(CatalogCall::Search, limited);
    assert_eq!(open_artist(&world, &browse), complete);
}

// --- Playlists ---------------------------------------------------------------------------------

#[test]
fn a_playlist_of_the_library_stays_fresh_until_its_snapshot_changes() {
    let world = World::new();
    let browse = world.browse();
    let old = world.publish_playlist("1", Some("a"));
    world.remote.set_playlists(vec![old.playlist.clone()]);
    world.sync().unwrap();
    let ask = || open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
    ask();
    world.clock.advance(HOUR);
    assert_eq!(ask(), [Ok(old.clone())]);
    assert_eq!(world.catalog.script.calls(CatalogCall::Playlist), 1);

    let new = world.publish_playlist("2", Some("a b"));
    world.remote.set_playlists(vec![new.playlist.clone()]);
    world.sync().unwrap();
    assert_eq!(ask(), [Ok(old), Ok(new)]);
}

#[test]
fn a_playlist_the_listing_believes_current_can_be_brought_up_to_date() {
    let world = World::new();
    let browse = world.browse();
    let old = world.publish_playlist("1", Some("a"));
    world.remote.set_playlists(vec![old.playlist.clone()]);
    world.sync().unwrap();
    open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
    let new = world.publish_playlist("2", Some("a b"));
    let pages = open(&world, |deliver| {
        browse.insisting(Arc::new(|_| {})).playlist(&"mix".into(), deliver);
    });
    assert_eq!(pages, [Ok(old), Ok(new.clone())]);
    // It is then what everyone sees.
    assert_eq!(open(&world, |deliver| browse.playlist(&"mix".into(), deliver)), [Ok(new)]);
}

#[test]
fn a_playlist_fetched_before_the_listing_knew_is_not_fetched_again() {
    let world = World::new();
    let browse = world.browse();
    let old = world.publish_playlist("1", Some("a"));
    world.remote.set_playlists(vec![old.playlist]);
    world.sync().unwrap();
    let new = world.publish_playlist("2", Some("a b"));
    let ask = || open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
    ask();
    assert_eq!(world.library.listed_playlist(&"mix".into()).unwrap(), new.playlist);
    assert_eq!(ask(), [Ok(new)]);
    assert_eq!(world.catalog.script.calls(CatalogCall::Playlist), 1);
}

#[test]
fn a_hidden_playlist_is_completed_by_the_second_provider() {
    let world = World::new();
    let browse = world.browse();
    let hidden = world.publish_playlist("1", None);
    world.catalog.add_hidden_playlist("mix".into(), sample::tracks("a b"));
    let expected = PlaylistDetail { tracks: Some(sample::tracks("a b")), ..hidden };
    let pages = open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
    assert_eq!(pages, [Ok(expected)]);
}

#[test]
fn a_playlist_hidden_for_a_moment_is_asked_again_next_time() {
    let world = World::new();
    let browse = world.browse();
    world.publish_playlist("1", None);
    world.catalog.add_hidden_playlist("mix".into(), sample::tracks("a"));
    world.catalog.script.fail_once(CatalogCall::HiddenPlaylist, PortError::Offline);
    let ask = || {
        let page = open(&world, |deliver| browse.playlist(&"mix".into(), deliver)).remove(0);
        page.unwrap().tracks
    };
    assert_eq!(ask(), None);
    assert_eq!(ask(), Some(sample::tracks("a")));
}

#[test]
fn a_hidden_playlist_can_still_be_shown_without_its_tracks() {
    let world = World::new();
    let hidden = world.publish_playlist("1", None);
    let with_provider = world.browse();
    let ports = BrowsePorts {
        hidden_playlists: None,
        catalog: world.catalog.clone(),
        insights: world.catalog.clone(),
        lyrics: world.catalog.clone(),
        library: world.library.clone(),
        pages: super::Pages::new(Arc::new(super::MemoryPageCache::default()), world.clock.clone()),
        jobs: world.jobs(),
    };
    for browse in [with_provider, Browse::new(ports)] {
        let pages = open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
        assert_eq!(pages, [Ok(hidden.clone())]);
    }
}

#[test]
fn a_page_read_before_an_edit_never_replaces_it() {
    for edit_reaches_the_service_first in [false, true] {
        let world = World::new();
        let (browse, playlists) = (world.browse(), world.playlists());
        let old = world.publish_playlist("1", Some("a"));
        world.remote.set_playlists(vec![old.playlist.clone()]);
        open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
        world.clock.advance(HOUR);

        // The user edits the kept page while the answer to a refresh travels.
        let (screen, jobs) = (Received::default(), world.jobs.clone());
        world.catalog.script.during(CatalogCall::Playlist, move || {
            playlists.edit(&old, PlaylistEdit::Append(sample::tracks("b")), Arc::new(|_| {}));
            if edit_reaches_the_service_first {
                jobs.run_one();
            }
        });
        world.publish_playlist("2", Some("a z"));
        browse.playlist(&"mix".into(), screen.sink());
        assert_eq!(ids(screen.only().unwrap().tracks.as_deref().unwrap()), ["a"]);
        world.jobs.run_all();
        assert_eq!(screen.take(), []);
        assert_eq!(world.kept_ids(), ["a", "b"]);
    }
}

#[test]
fn a_page_fetched_while_an_edit_waits_never_replaces_it() {
    let world = World::new();
    let (browse, playlists) = (world.browse(), world.playlists());
    let old = world.publish_playlist("1", Some("a"));
    open(&world, |deliver| browse.playlist(&"mix".into(), deliver));
    world.clock.advance(HOUR);
    let screen = Received::default();
    let (again, jobs, sink) = (browse.clone(), world.jobs.clone(), screen.sink());
    world.remote.script.during(LibraryCall::AppendTracks, move || {
        again.playlist(&"mix".into(), sink);
        jobs.run_one();
    });
    world.remote.set_playlists(vec![old.playlist.clone()]);
    playlists.edit(&old, PlaylistEdit::Append(sample::tracks("b")), Arc::new(|_| {}));
    world.clock.advance(HOUR);
    world.jobs.run_all();
    let shown: Vec<_> = screen.take().into_iter().map(Result::unwrap).collect();
    assert_eq!(shown.len(), 1, "only the edited page is shown");
    assert_eq!(ids(shown[0].tracks.as_deref().unwrap()), ["a", "b"]);
    assert_eq!(world.kept_ids(), ["a", "b"]);
}

#[test]
fn a_description_fetched_while_a_rename_waits_does_not_undo_it_in_the_listing() {
    let world = World::new();
    let (browse, playlists) = (world.browse(), world.playlists());
    let old = world.publish_playlist("1", Some("a"));
    world.remote.set_playlists(vec![old.playlist.clone()]);
    world.sync().unwrap();
    let jobs = world.jobs.clone();
    world.remote.script.before(LibraryCall::RenamePlaylist, move || {
        browse.playlist(&"mix".into(), Arc::new(|_| {}));
        jobs.run_one();
    });
    let edit = PlaylistEdit::Rename { name: "Evening".into(), description: String::new() };
    playlists.edit(&old, edit, Arc::new(|_| {}));
    world.page_cache.clear().unwrap();
    world.jobs.run_all();
    assert_eq!(world.catalog.script.calls(CatalogCall::Playlist), 1);
    assert_eq!(&*world.library.playlists().unwrap()[0].name, "Evening");
}

impl World {
    fn kept_ids(&self) -> Vec<String> {
        let (text, _) = self.page_cache.get("playlist:mix", 0).unwrap().unwrap();
        let detail: PlaylistDetail = serde_json::from_str(&text).unwrap();
        detail.tracks.unwrap().iter().map(|track| track.id.to_string()).collect()
    }
}

// --- Lyrics ------------------------------------------------------------------------------------

#[test]
fn lyrics_are_kept_and_their_absence_is_an_answer() {
    let world = World::new();
    let browse = world.browse();
    let lyrics = Lyrics::unsynced(["la", "la"], "test");
    world.catalog.add_lyrics("sung".into(), lyrics.clone());
    let sung = open(&world, |deliver| browse.lyrics(&"sung".into(), deliver));
    assert_eq!(sung, [Ok(Some(Arc::new(lyrics)))]);
    assert_eq!(open(&world, |deliver| browse.lyrics(&"other".into(), deliver)), [Ok(None)]);
    world.catalog.script.fail(CatalogCall::Lyrics, PortError::Unsupported);
    assert_eq!(open(&world, |deliver| browse.lyrics(&"sung".into(), deliver)), sung);
    let unknown = open(&world, |deliver| browse.lyrics(&"third".into(), deliver));
    assert_eq!(unknown, [Err(PortError::Unsupported)]);
}
