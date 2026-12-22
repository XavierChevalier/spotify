use std::{sync::Arc, time::Duration};

use sillon_domain::Track;

use super::{Received, World};
use crate::{
    library::{Home, HomeItem, HomePage, HomePorts, HomeSectionKind},
    ports::{PortError, PortResult, TimeRange},
    testing::{LibraryCall, sample},
};

const HOUR: Duration = Duration::from_hours(1);

impl World {
    fn home(&self) -> Arc<Home> {
        Home::new(HomePorts {
            history: self.remote.clone(),
            library: self.library.clone(),
            pages: self.pages.clone(),
            state: self.state.clone(),
            clock: self.clock.clone(),
            jobs: self.jobs(),
        })
    }

    fn open(&self, home: &Arc<Home>) -> Vec<PortResult<HomePage>> {
        let screen = Received::default();
        home.load(screen.sink());
        self.jobs.run_all();
        screen.take()
    }

    /// What the page shows in the end.
    fn page(&self, home: &Arc<Home>) -> HomePage {
        self.open(home).pop().unwrap().unwrap()
    }
}

fn on_album(id: &str, album: &str) -> Track {
    let mut track = sample::track(id);
    track.album.id = album.into();
    track
}

fn section(page: &HomePage, kind: HomeSectionKind) -> Vec<String> {
    let section = page.sections.iter().find(|section| section.kind == kind);
    section.map_or(vec![], |section| {
        section.items.iter().map(|item| item.uri().to_string().replace("spotify:", "")).collect()
    })
}

fn kinds(page: &HomePage) -> Vec<HomeSectionKind> {
    page.sections.iter().map(|section| section.kind).collect()
}

/// An account that listens to music and saved twenty-five albums.
fn furnished() -> World {
    let world = World::new();
    world.remote.set_recently_played(vec![
        on_album("a", "one"),
        on_album("b", "one"),
        on_album("a", "one"),
        on_album("c", "two"),
    ]);
    world.remote.set_top_tracks(TimeRange::Short, sample::tracks("x y"));
    world.remote.set_top_artists(TimeRange::Medium, vec![sample::artist("ana")]);
    world.remote.set_albums((0..25).map(|i| sample::album(&format!("s{i}"))).collect());
    world.sync().unwrap();
    world
}

#[test]
fn every_section_is_built_from_the_history_and_the_library() {
    let world = furnished();
    let page = world.page(&world.home());
    assert_eq!(
        kinds(&page),
        [
            HomeSectionKind::Resume,
            HomeSectionKind::RecentlyPlayed,
            HomeSectionKind::OnRepeat,
            HomeSectionKind::YourArtists,
            HomeSectionKind::Rediscover,
        ]
    );
    assert_eq!(section(&page, HomeSectionKind::RecentlyPlayed), ["track:a", "track:b", "track:c"]);
    assert_eq!(section(&page, HomeSectionKind::OnRepeat), ["track:x", "track:y"]);
    assert_eq!(section(&page, HomeSectionKind::YourArtists), ["artist:ana"]);
    assert_eq!(section(&page, HomeSectionKind::Rediscover).len(), 10);
}

#[test]
fn an_album_can_be_resumed_once_several_of_its_tracks_were_played() {
    let world = furnished();
    let page = world.page(&world.home());
    assert_eq!(section(&page, HomeSectionKind::Resume), ["album:one"]);
}

#[test]
fn an_artist_played_across_albums_can_be_resumed() {
    let world = World::new();
    let by_ana = ["a", "b", "c"].map(|id| {
        let mut track = sample::track(id);
        track.artists[0].id = "ana".into();
        track
    });
    world.remote.set_recently_played(by_ana.to_vec());
    world.remote.set_artists(vec![sample::artist("ana")]);
    world.sync().unwrap();
    let page = world.page(&world.home());
    assert_eq!(section(&page, HomeSectionKind::Resume), ["artist:ana"]);
}

#[test]
fn what_was_started_in_sillon_comes_first_and_survives_a_restart() {
    let world = furnished();
    let home = world.home();
    home.played(sample::playlist("mix"));
    home.played(sample::album("one"));
    home.played(sample::artist("bo"));
    home.played(sample::playlist("mix"));
    home.played(sample::track("t"));
    let page = world.page(&world.home());
    assert_eq!(section(&page, HomeSectionKind::Resume), ["playlist:mix", "artist:bo", "album:one"]);
}

#[test]
fn only_the_latest_plays_can_be_resumed() {
    let world = World::new();
    let home = world.home();
    (0..10).for_each(|i| home.played(sample::album(&i.to_string())));
    let resume = section(&world.page(&home), HomeSectionKind::Resume);
    assert_eq!((resume.len(), &*resume[0], &*resume[7]), (8, "album:9", "album:2"));
}

#[test]
fn followed_artists_replace_missing_favorites() {
    let world = furnished();
    world.remote.set_artists(vec![sample::artist("followed")]);
    world.sync().unwrap();
    world.remote.script.fail(LibraryCall::TopArtists, PortError::Forbidden);
    let page = world.page(&world.home());
    assert_eq!(section(&page, HomeSectionKind::YourArtists), ["artist:followed"]);
}

#[test]
fn rediscovered_albums_change_every_day_but_not_during_the_day() {
    let world = furnished();
    let home = world.home();
    let pick = || section(&world.page(&home), HomeSectionKind::Rediscover);
    let morning = pick();
    world.clock.advance(23 * HOUR);
    assert_eq!(pick(), morning);

    world.library.add(sample::album("new"));
    let evening = pick();
    let kept = evening.iter().filter(|album| morning.contains(album)).count();
    assert!(kept >= 9, "saving one album changes one card at most");

    world.clock.advance(HOUR);
    assert_ne!(pick(), evening);
}

#[test]
fn the_last_known_home_shows_at_once() {
    let world = furnished();
    let old = world.page(&world.home());
    world.remote.set_top_tracks(TimeRange::Short, sample::tracks("z"));
    let screen = Received::default();
    world.home().load(screen.sink());
    assert_eq!(screen.take(), [Ok(old)]);
    world.jobs.run_all();
    let new = screen.only().unwrap();
    assert_eq!(section(&new, HomeSectionKind::OnRepeat), ["track:z"]);
}

#[test]
fn a_home_that_did_not_change_is_delivered_once() {
    let world = furnished();
    let home = world.home();
    world.open(&home);
    assert_eq!(world.open(&home).len(), 1);
}

#[test]
fn a_failing_section_disappears_without_failing_the_page() {
    let world = furnished();
    world.remote.script.fail(LibraryCall::TopTracks, PortError::Forbidden);
    let page = world.page(&world.home());
    assert_eq!(section(&page, HomeSectionKind::OnRepeat), [""; 0]);
    assert_eq!(page.sections.len(), 4);
}

#[test]
fn losing_the_network_keeps_the_last_known_sections() {
    let world = furnished();
    let home = world.home();
    let known = world.page(&home);
    for call in [LibraryCall::TopTracks, LibraryCall::TopArtists, LibraryCall::RecentlyPlayed] {
        world.remote.script.fail(call, PortError::Offline);
    }
    assert_eq!(world.open(&home), [Ok(known)]);
    home.played(sample::playlist("mix"));
    let resume = section(&world.page(&home), HomeSectionKind::Resume);
    assert_eq!(resume, ["playlist:mix", "album:one"]);
}

#[test]
fn a_home_with_nothing_at_all_to_show_tells_why() {
    let world = World::new();
    assert_eq!(world.open(&world.home()), [Ok(HomePage::default())], "a new account");
    let world = World::new();
    for call in [LibraryCall::TopTracks, LibraryCall::TopArtists, LibraryCall::RecentlyPlayed] {
        world.remote.script.fail(call, PortError::Offline);
    }
    assert_eq!(world.open(&world.home()), [Err(PortError::Offline)]);
}

#[test]
fn a_card_of_an_album_keeps_its_artists() {
    let world = World::new();
    let home = world.home();
    let album = sample::album("one");
    home.played(album.clone());
    let page = world.page(&home);
    let expected = HomeItem::Album { album: album.reference(), artists: album.artists };
    assert_eq!(page.sections[0].items, [expected]);
}

#[test]
fn the_user_who_refreshes_learns_what_could_not_be_reached() {
    let world = furnished();
    let home = world.home();
    let known = world.page(&home);
    let refresh = || {
        let (screen, ending) = (Received::default(), Received::default());
        home.refresh(screen.sink(), ending.sink());
        world.jobs.run_all();
        assert_eq!(screen.take(), [Ok(known.clone())], "what is known stays");
        ending.only()
    };
    assert_eq!(refresh(), Ok(()));
    world.remote.script.fail(LibraryCall::TopTracks, PortError::Offline);
    assert_eq!(refresh(), Err(PortError::Offline));
}

#[test]
fn a_section_the_account_cannot_have_is_no_failure_of_the_refresh() {
    let world = furnished();
    let refresh = || {
        let ending = Received::default();
        world.home().refresh(Arc::new(|_| {}), ending.sink());
        world.jobs.run_all();
        ending.only()
    };
    world.remote.script.fail(LibraryCall::RecentlyPlayed, PortError::Forbidden);
    assert_eq!(refresh(), Ok(()));
    // Nor does it hide one that is.
    world.remote.script.fail(LibraryCall::TopTracks, PortError::Offline);
    assert_eq!(refresh(), Err(PortError::Offline));
}
