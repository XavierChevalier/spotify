use std::time::Duration;

use sillon_application::{
    Notice,
    ports::{ArtistDetail, PlaylistDetail, PortError, TimeRange},
    testing::{CatalogCall, LibraryCall, sample},
};
use sillon_domain::{MediaUri, Playlist, UserRef};
use sillon_presentation::{
    BusyState, CollectionKind, Intent, LibraryItem, Route, SearchFilter, SearchView, Subtitle, Tab,
};

use crate::harness::{App, Outside, publish_album, publish_playlist, titles};

#[test]
fn an_album_shows_its_name_at_once_and_its_tracks_when_they_arrive() {
    let outside = Outside::default();
    let album = publish_album(&outside, "x", "a b");
    outside.account.set_albums(vec![album]);
    let mut app = App::signed_in(outside);

    app.send_only(Intent::Open(Route::Album("x".into())));
    let page = app.screen().collection;
    assert_eq!((&*page.header.title, page.busy), ("Album x", BusyState::Loading));

    app.settle();
    let page = app.screen().collection;
    assert_eq!(page.busy, BusyState::Ready);
    assert_eq!(titles(&page.tracks), ["Track a", "Track b"]);
    assert_eq!(page.header.total, 2 * sample::TRACK_DURATION);
    assert!(page.header.saved && !page.header.editable);
    assert!(page.tracks.iter().all(|row| row.artwork.is_none()), "numbers instead of pictures");
}

#[test]
fn a_page_that_cannot_load_offers_to_try_again() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a");
    let mut app = App::signed_in(outside);
    app.outside.catalog.script.fail_once(CatalogCall::Album, PortError::Offline);
    app.send(Intent::Open(Route::Album("x".into())));
    assert_eq!(app.screen().collection.busy, BusyState::Failed(PortError::Offline));
    app.send(Intent::Refresh);
    assert_eq!(app.screen().collection.tracks.len(), 1);
}

#[test]
fn a_page_pulled_down_shows_what_changed_elsewhere() {
    let outside = Outside::default();
    let old = publish_playlist(&outside, "p", "a");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Playlist("p".into())));
    let playlist = Playlist { snapshot: "later".into(), ..old };
    let tracks = Some(sample::tracks("a b"));
    app.outside.catalog.add_playlist(PlaylistDetail { playlist, tracks });
    app.send(Intent::Refresh);
    assert_eq!(titles(&app.screen().collection.tracks), ["Track a", "Track b"]);

    app.outside.catalog.script.fail(CatalogCall::Playlist, PortError::Offline);
    app.send(Intent::Refresh);
    let page = app.screen().collection;
    assert_eq!((page.busy, page.tracks.len()), (BusyState::Ready, 2), "nothing is lost offline");
}

#[test]
fn a_page_that_was_not_kept_stays_when_it_is_pulled_down_offline() {
    let outside = Outside::default();
    let detail = ArtistDetail { artist: sample::artist("ana"), albums: vec![sample::album("x")] };
    outside.catalog.add_artist(detail);
    let script = &outside.catalog.script;
    script.fail_once(CatalogCall::RelatedArtists, PortError::Offline);
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Artist("ana".into())));
    app.outside.catalog.script.fail(CatalogCall::Artist, PortError::Offline);
    app.send(Intent::Online(false));
    app.send(Intent::Online(true));
    assert_eq!(app.screen().notice, None, "nobody asked for it");
    app.send(Intent::Refresh);
    let page = app.screen().artist;
    assert_eq!((page.busy, page.albums.len()), (BusyState::Ready, 1));
    assert_eq!(failure(&app), Some(PortError::Offline));
}

/// What the notice on screen says about something that did not work.
fn failure(app: &App) -> Option<PortError> {
    match app.screen().notice?.notice {
        Notice::ActionFailed(error) => Some(error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_library_that_cannot_be_refreshed_says_so_to_who_asked() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a"));
    let mut app = App::signed_in(outside);
    app.send(Intent::SelectTab(Tab::Library));
    app.outside.account.script.fail(LibraryCall::LikedTracks, PortError::Forbidden);
    app.send(Intent::Online(false));
    app.send(Intent::Online(true));
    assert_eq!(app.screen().notice, None, "nobody asked for it");

    app.send(Intent::Refresh);
    assert_eq!(failure(&app), Some(PortError::Forbidden));
    let library = app.screen().library;
    assert_eq!((library.busy, library.items.len()), (BusyState::Ready, 1));

    let mut app = app.restart();
    app.send_only(Intent::SelectTab(Tab::Library));
    app.send_only(Intent::Refresh);
    app.send_only(Intent::SelectTab(Tab::Listen));
    app.settle();
    assert_eq!(app.screen().notice, None, "the user has gone elsewhere");
}

#[test]
fn a_service_that_asks_to_slow_down_is_heard_by_who_pulls() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a"));
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::LikedTracks));
    let slow_down = PortError::RateLimited { retry_after: Duration::from_secs(30) };
    app.outside.account.script.fail(LibraryCall::LikedTracks, slow_down.clone());
    app.send(Intent::Refresh);
    assert_eq!(failure(&app), Some(slow_down));
    let told = app.screen().notice;
    app.wait(Duration::from_mins(2));
    assert_eq!(app.screen().notice, told, "the next rounds are automatic");
}

#[test]
fn pulling_what_was_kept_says_why_nothing_comes() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a"));
    outside.account.set_top_tracks(TimeRange::Short, sample::tracks("a"));
    publish_album(&outside, "x", "a");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    // The phone believes that it has a network.
    app.outside.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    app.outside.account.script.fail(LibraryCall::LikedTracks, PortError::Offline);
    app.outside.account.script.fail(LibraryCall::TopTracks, PortError::Offline);
    assert_eq!(app.screen().notice, None);

    let ask = |app: &mut App, what: &str| {
        let before = app.screen().notice.map_or(0, |notice| notice.id);
        app.send(Intent::Refresh);
        assert_eq!(failure(app), Some(PortError::Offline), "{what}");
        assert_eq!(app.screen().notice.unwrap().id, before + 1, "{what}: said once");
        assert!(!app.screen().shell.refreshing, "{what}");
    };
    ask(&mut app, "album");
    assert_eq!(app.screen().collection.tracks.len(), 1);
    app.send(Intent::Back);
    ask(&mut app, "home");
    assert!(!app.screen().home.sections.is_empty());
    app.send(Intent::SelectTab(Tab::Library));
    ask(&mut app, "library");

    // An empty page explains itself where its content would be.
    let told = app.screen().notice;
    app.send(Intent::Open(Route::Album("unknown".into())));
    app.outside.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    app.send(Intent::Refresh);
    assert!(matches!(app.screen().collection.busy, BusyState::Failed(_)));
    assert_eq!(app.screen().notice, told);
}

#[test]
fn a_late_answer_does_not_replace_the_page_on_screen() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a");
    publish_album(&outside, "y", "b");
    let mut app = App::signed_in(outside);
    app.send_only(Intent::Open(Route::Album("x".into())));
    app.send_only(Intent::Open(Route::Album("y".into())));
    app.settle();
    assert_eq!(titles(&app.screen().collection.tracks), ["Track b"]);
    app.send(Intent::Back);
    assert_eq!(titles(&app.screen().collection.tracks), ["Track a"]);
}

#[test]
fn back_leaves_the_app_from_the_first_page_only() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::Open(Route::Settings));
    app.send(Intent::ShowSleepTimer);
    app.send(Intent::Back);
    assert!(app.screen().sheet.is_none());
    assert_eq!(app.screen().shell.page, Some(Route::Settings));
    app.send(Intent::Back);
    assert_eq!((app.screen().shell.page, app.screen().left), (None, 0));
    app.send(Intent::Back);
    assert_eq!(app.screen().left, 1);
}

#[test]
fn liking_a_track_shows_everywhere_at_once() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    let uri = sample::track("a").uri();

    app.send_only(Intent::ToggleLike(uri.clone()));
    let screen = app.screen();
    assert!(screen.collection.tracks[0].liked && !screen.collection.tracks[1].liked);
    assert!(screen.player.liked);
    app.settle();
    assert!(app.outside.account.holds(&uri));
    assert_eq!(app.screen().library.items, [LibraryItem::LikedTracks { count: 1 }]);

    app.send(Intent::ToggleLike(uri.clone()));
    assert!(!app.screen().player.liked && !app.outside.account.holds(&uri));
}

#[test]
fn a_like_the_service_refuses_is_undone_with_a_word() {
    let outside = Outside::default();
    publish_album(&outside, "x", "a");
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.outside.account.script.fail(LibraryCall::Add, PortError::Forbidden);
    app.send(Intent::ToggleLike(sample::track("a").uri()));
    assert!(!app.screen().collection.tracks[0].liked);
    assert!(app.screen().notice.is_some());
}

#[test]
fn liked_tracks_can_be_searched() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("one two three"));
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::LikedTracks));
    let page = app.screen().collection;
    assert_eq!((page.header.kind, page.tracks.len()), (CollectionKind::LikedTracks, 3));
    assert!(page.tracks.iter().all(|row| row.liked && row.artwork.is_some()));

    app.send(Intent::FilterPage("two".into()));
    let page = app.screen().collection;
    assert_eq!(titles(&page.tracks), ["Track two"]);
    assert_eq!(
        page.header.subtitle,
        Subtitle::TrackCount(3),
        "the filter hides, it removes nothing"
    );
}

#[test]
fn a_playlist_whose_content_is_hidden_can_still_be_played_elsewhere() {
    let outside = Outside::default();
    let mut playlist = sample::playlist("p");
    playlist.owner = UserRef { id: "someone".into(), name: "Someone".into() };
    outside.speakers.publish(playlist.uri(), &sample::tracks("a b"));
    outside.catalog.add_playlist(PlaylistDetail { playlist, tracks: None });
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Playlist("p".into())));
    let page = app.screen().collection;
    assert!(page.hidden_content && page.busy == BusyState::Ready && !page.header.editable);

    app.send(Intent::PlayAll { uri: None, shuffled: None });
    assert_eq!(app.outside.speakers.track(), ("a".into(), true));
}

#[test]
fn an_artist_page_plays_its_popular_tracks() {
    let outside = Outside::default();
    let artist = sample::artist("ana");
    outside
        .catalog
        .add_artist(ArtistDetail { artist: artist.clone(), albums: vec![sample::album("x")] });
    outside.catalog.add_insights("ana".into(), sample::tracks("a b"), vec![sample::artist("bea")]);
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Artist("ana".into())));
    let page = app.screen().artist;
    assert_eq!((page.popular.len(), page.albums.len(), page.related.len()), (2, 1, 1));

    app.send(Intent::PlayRow(1));
    assert_eq!(app.outside.speakers.track().0, "b");
    assert!(app.screen().artist.playing);
    app.send(Intent::ToggleLike(artist.uri()));
    assert!(app.screen().artist.followed);
}

#[test]
fn searching_waits_for_a_pause_then_remembers_what_was_useful() {
    let outside = Outside::default();
    for id in ["blue", "blues"] {
        outside.catalog.add_track(sample::track(id));
    }
    let mut app = App::signed_in(outside);
    app.send(Intent::SelectTab(Tab::Search));
    let before = app.outside.catalog.script.calls(CatalogCall::Search);
    for text in ["t", "tr", "track blue"] {
        app.send(Intent::QueryChanged(text.into()));
    }
    assert_eq!(app.outside.catalog.script.calls(CatalogCall::Search), before);
    assert_eq!(app.screen().search.busy, BusyState::Loading);

    app.wait(Duration::from_millis(300));
    assert_eq!(app.outside.catalog.script.calls(CatalogCall::Search), before + 1);
    let search = app.screen().search;
    assert!(titles(&search.tracks).contains(&"Track blue"));
    assert!(search.recent.is_empty(), "nothing was chosen yet");

    app.send(Intent::PlayRow(0));
    assert_eq!(*app.screen().search.recent, ["track blue".into()]);
    app.send(Intent::RecentSearchRemoved(0));
    assert!(app.screen().search.recent.is_empty());
}

#[test]
fn a_pulled_page_shows_that_it_waits_until_the_answer() {
    let outside = Outside::default();
    outside.account.set_liked(sample::tracks("a"));
    outside.account.set_top_tracks(TimeRange::Short, sample::tracks("a"));
    publish_album(&outside, "x", "a");
    let mut app = App::signed_in(outside);
    let waits = |app: &App| app.screen().shell.refreshing;
    let places = [
        Intent::SelectTab(Tab::Listen),
        Intent::SelectTab(Tab::Library),
        Intent::Open(Route::LikedTracks),
        Intent::Open(Route::Album("x".into())),
    ];
    for place in places {
        app.send(place.clone());
        assert!(!waits(&app), "{place:?}: nobody asked for it");
        app.send_only(Intent::Refresh);
        assert!(waits(&app), "{place:?}");
        app.settle();
        assert!(!waits(&app), "{place:?}: nothing new is an answer too");
        assert_eq!(app.screen().notice, None, "{place:?}");
    }

    app.outside.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    for leave in [Intent::Back, Intent::SignOut] {
        app.send(Intent::Open(Route::Album("x".into())));
        app.send_only(Intent::Refresh);
        app.send_only(leave.clone());
        assert!(!waits(&app), "{leave:?}");
        app.settle();
        assert_eq!(app.screen().notice, None, "{leave:?}: the user has gone elsewhere");
    }
}

#[test]
fn an_empty_page_that_is_tried_again_only_shows_its_own_progress() {
    let mut app = App::signed_in(Outside::default());
    app.outside.catalog.script.fail(CatalogCall::Album, PortError::Offline);
    app.send(Intent::Open(Route::Album("unknown".into())));
    app.send_only(Intent::Refresh);
    assert!(!app.screen().shell.refreshing);
}

#[test]
fn a_search_without_answer_says_so_and_can_be_tried_again() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::SelectTab(Tab::Search));
    app.outside.catalog.script.fail_once(CatalogCall::Search, PortError::Offline);
    app.send(Intent::QueryChanged("nothing like it".into()));
    app.send(Intent::SubmitQuery);
    assert_eq!(app.screen().search.busy, BusyState::Failed(PortError::Offline));
    app.send(Intent::Refresh);
    assert!(app.screen().search.no_match);
}

#[test]
fn a_following_page_of_results_that_fails_can_be_asked_for_again() {
    let outside = Outside::default();
    for number in 0..40 {
        outside.catalog.add_track(sample::track(&number.to_string()));
    }
    let mut app = App::signed_in(outside);
    app.send(Intent::SelectTab(Tab::Search));
    app.send(Intent::QueryChanged("track".into()));
    app.send(Intent::SubmitQuery);
    app.send(Intent::SetSearchFilter(SearchFilter::Tracks));
    let first = app.screen().search;
    assert_eq!((first.tracks.len(), first.has_more, first.has_failed), (10, true, false));

    app.outside.catalog.script.fail_once(CatalogCall::Search, PortError::Offline);
    app.send(Intent::LoadMore);
    let after = app.screen().search;
    assert!(after.has_failed, "nothing asks again but the user");
    let after = SearchView { has_failed: false, ..after };
    assert_eq!(after, first, "what was found stays, and there is still more");
    app.send(Intent::LoadMore);
    let search = app.screen().search;
    assert_eq!((search.tracks.len(), search.has_failed), (20, false));
}

#[test]
fn the_filter_of_the_search_changes_what_a_row_plays() {
    let outside = Outside::default();
    for id in ["1", "2", "3", "4", "5", "6"] {
        outside.catalog.add_track(sample::track(id));
    }
    let mut app = App::signed_in(outside);
    app.send(Intent::SelectTab(Tab::Search));
    app.send(Intent::QueryChanged("track".into()));
    app.send(Intent::SubmitQuery);
    assert_eq!(app.screen().search.tracks.len(), 5);
    app.send(Intent::SetSearchFilter(SearchFilter::Tracks));
    let rows = app.screen().search.tracks;
    assert_eq!(rows.len(), 6);
    app.send(Intent::PlayRow(5));
    assert_eq!(MediaUri::Track(app.outside.speakers.track().0.as_str().into()), rows[5].uri);
}

#[test]
fn a_track_of_the_home_page_plays_when_tapped() {
    let outside = Outside::default();
    outside.account.set_top_tracks(TimeRange::Short, sample::tracks("a b"));
    let mut app = App::signed_in(outside);
    let home = app.screen().home;
    assert_eq!((home.busy, home.hour), (BusyState::Ready, 9));
    let card = home.sections.iter().flat_map(|section| &section.cards).next().unwrap().clone();
    app.send(Intent::PlayAll { uri: Some(card.uri), shuffled: None });
    assert_eq!(app.screen().player.title, card.title);
}

#[test]
fn the_library_follows_the_service_when_the_network_is_back() {
    let mut app = App::signed_in(Outside::default());
    app.send(Intent::Online(false));
    assert!(app.screen().shell.offline);
    app.outside.account.set_liked(sample::tracks("a"));
    app.send(Intent::Online(true));
    assert!(!app.screen().shell.offline);
    assert_eq!(app.screen().library.items, [LibraryItem::LikedTracks { count: 1 }]);
}

#[test]
fn a_service_that_asks_to_slow_down_is_asked_again_later() {
    let mut app = App::signed_in(Outside::default());
    app.outside.account.set_liked(sample::tracks("a"));
    let retry_after = Duration::from_secs(30);
    app.outside
        .account
        .script
        .fail_once(LibraryCall::LikedTracks, PortError::RateLimited { retry_after });
    app.send(Intent::SelectTab(Tab::Library));
    app.send(Intent::Refresh);
    assert!(app.screen().library.items.is_empty());
    assert!(app.screen().library.syncing);
    app.wait(Duration::from_secs(31));
    let library = app.screen().library;
    assert_eq!(library.items, [LibraryItem::LikedTracks { count: 1 }]);
    assert!(!library.syncing);
}

#[test]
fn nothing_is_drawn_while_the_app_is_hidden() {
    let outside = Outside::default();
    publish_playlist(&outside, "p", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::PlayAll { uri: Some(sample::playlist("p").uri()), shuffled: None });
    app.send(Intent::Paused);
    let updates = app.screen().updates;
    app.wait(sample::TRACK_DURATION + Duration::from_secs(5));
    assert_eq!(app.screen().updates, updates);
    app.send(Intent::Resumed);
    assert_eq!(&*app.screen().player.title, "Track b");
}

#[test]
fn the_phone_can_sleep_when_nothing_plays_and_nobody_watches() {
    let mut app = App::signed_in(Outside::default());
    assert!(app.controller.next_wakeup().is_some());
    app.send(Intent::Paused);
    assert_eq!(app.controller.next_wakeup(), None);
}

#[test]
fn only_what_changed_is_drawn_again() {
    let mut app = App::signed_in(Outside::default());
    let updates = app.screen().updates;
    app.send(Intent::Tick);
    app.send(Intent::Tick);
    assert_eq!(app.screen().updates, updates);
}
