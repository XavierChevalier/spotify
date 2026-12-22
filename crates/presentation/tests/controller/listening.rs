use std::time::Duration;

use sillon_application::{
    Notice, PlaybackStatus,
    ports::{MediaCommand, PortError},
    testing::{CatalogCall, FakeRemote, sample},
};
use sillon_domain::{LyricLine, Lyrics, MediaUri};
use sillon_presentation::{
    BusyState, Intent, ItemAction, Origin, Route, SheetView, Tab, TrackState,
};

use crate::harness::{App, Outside, publish_album, publish_playlist, titles};

fn on_speaker(tracks: &str) -> App {
    let outside = Outside::default();
    publish_album(&outside, "x", tracks);
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app
}

fn in_app(tracks: &str) -> App {
    let outside = Outside::default();
    publish_album(&outside, "x", tracks);
    let mut app = App::in_app(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app
}

fn heard(speakers: &FakeRemote) -> String {
    speakers.track().0
}

#[test]
fn tapping_a_row_plays_the_page_from_there() {
    let mut app = on_speaker("a b c");
    app.send(Intent::PlayRow(1));
    assert_eq!(app.outside.speakers.track(), ("b".into(), true));
    // The first look at the speaker tells its name.
    app.wait(Duration::from_secs(1));
    let screen = app.screen();
    assert_eq!(&*screen.player.title, "Track b");
    assert_eq!(screen.player.origin, Origin::Named("Album x".into()));
    assert_eq!(screen.player.device.as_deref(), Some("Device kitchen"));
    assert!(screen.collection.playing);
    let states: Vec<_> = screen.collection.tracks.iter().map(|row| row.state).collect();
    assert_eq!(states, [TrackState::Idle, TrackState::Current, TrackState::Idle]);
}

#[test]
fn the_button_of_a_page_pauses_what_it_started() {
    let mut app = on_speaker("a b");
    let play = Intent::PlayAll { uri: None, shuffled: None };
    app.send(play.clone());
    app.send(Intent::Next);
    app.send(play.clone());
    assert_eq!(app.outside.speakers.track(), ("b".into(), false));
    assert!(!app.screen().collection.playing);
    app.send(play);
    assert_eq!(app.outside.speakers.track(), ("b".into(), true), "it does not start over");
}

#[test]
fn a_card_plays_without_opening_its_page() {
    let outside = Outside::default();
    let playlist = publish_playlist(&outside, "p", "a b");
    let mut app = App::signed_in(outside);
    app.send(Intent::PlayAll { uri: Some(playlist.uri()), shuffled: None });
    assert_eq!(heard(&app.outside.speakers), "a");
    assert_eq!(app.screen().shell.page, None);
    assert_eq!(app.screen().player.origin, Origin::Named("Playlist p".into()));
}

#[test]
fn what_was_played_is_offered_again_on_the_home_page() {
    let outside = Outside::default();
    let playlist = publish_playlist(&outside, "p", "a");
    let mut app = App::signed_in(outside);
    app.send(Intent::PlayAll { uri: Some(playlist.uri()), shuffled: None });
    app.send(Intent::Refresh);
    let home = app.screen().home;
    assert!(home.sections.iter().flat_map(|it| &it.cards).any(|card| card.uri == playlist.uri()));
}

#[test]
fn a_track_that_cannot_be_played_says_so() {
    let outside = Outside::default();
    let mut gone = sample::track("gone");
    gone.playable = false;
    outside.account.set_liked(vec![gone, sample::track("a")]);
    let mut app = App::signed_in(outside);
    app.send(Intent::Open(Route::LikedTracks));
    app.send(Intent::PlayRow(0));
    let expected = Notice::TrackUnavailable { title: "Track gone".into() };
    assert_eq!(app.screen().notice.unwrap().notice, expected);
    assert!(!app.screen().player.visible);
}

#[test]
fn the_time_moves_while_music_plays_and_stops_with_it() {
    let mut app = in_app("a b");
    app.send(Intent::PlayRow(0));
    app.engine.start();
    app.settle();
    app.wait(Duration::from_secs(5));
    assert_eq!(app.screen().player.position.as_secs(), 5);
    app.send(Intent::TogglePlay);
    app.wait(Duration::from_secs(5));
    let player = app.screen().player;
    assert_eq!((player.position.as_secs(), player.status), (5, PlaybackStatus::Paused));
}

#[test]
fn the_queue_shows_what_was_added_by_hand_first() {
    let mut app = in_app("a b c");
    app.send(Intent::PlayRow(0));
    app.send(Intent::SetPlayerOpen(true));
    app.send(Intent::SetQueueOpen(true));
    app.send(Intent::Enqueue(sample::track("c").uri()));
    let queue = app.screen().queue;
    assert_eq!(&*queue.current.unwrap().title, "Track a");
    let rows = |rows: &[(_, sillon_presentation::TrackRow)]| {
        rows.iter().map(|(_, row)| row.title.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(rows(&queue.manual), ["Track c"]);
    assert_eq!(rows(&queue.following), ["Track b", "Track c"]);
    assert!(queue.editable);

    app.send(Intent::QueueJump(queue.following[1].0));
    assert_eq!(app.engine.track(), "c");
}

#[test]
fn a_whole_album_can_be_queued_from_its_card() {
    let outside = Outside::default();
    let album = publish_album(&outside, "y", "d e");
    outside.account.set_albums(vec![album.clone()]);
    publish_album(&outside, "x", "a");
    let mut app = App::in_app(outside);
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    app.send(Intent::SelectTab(Tab::Library));
    app.send(Intent::ShowActions(album.uri()));
    app.send(Intent::Act(ItemAction::AddToQueue));
    assert!(app.screen().sheet.is_none());
    app.send(Intent::Next);
    assert_eq!(app.engine.track(), "d");
}

#[test]
fn the_sheet_of_a_track_leads_to_its_album_and_artist() {
    let mut app = on_speaker("a");
    app.send(Intent::PlayRow(0));
    app.send(Intent::SetPlayerOpen(true));
    app.send(Intent::ShowActions(sample::track("a").uri()));
    let SheetView::Actions { item, entries } = app.sheet() else { panic!("not the actions") };
    assert_eq!(&*item.title, "Track a");
    assert!(entries.iter().any(|entry| entry.action == ItemAction::StartRadio));
    assert!(!entries.iter().any(|entry| entry.action == ItemAction::RemoveFromPlaylist));

    app.send(Intent::Act(ItemAction::GoToArtist));
    let shell = app.screen().shell;
    assert_eq!(shell.page, Some(Route::Artist("artist-a".into())));
    assert!(!shell.player_open, "the page is not hidden behind the player");
}

#[test]
fn lyrics_follow_the_music_line_by_line() {
    let mut app = in_app("a");
    let line = |seconds, text: &str| LyricLine {
        start: Duration::from_millis(seconds),
        text: text.into(),
    };
    let lines = vec![line(0, "la"), line(2_500, "la la"), line(9_000, "la la la")];
    app.outside.catalog.add_lyrics("a".into(), Lyrics::synced(lines, "Test"));
    app.send(Intent::PlayRow(0));
    app.engine.start();
    app.settle();
    assert!(!app.screen().player.has_lyrics, "not asked for while the player is closed");
    app.send(Intent::SetPlayerOpen(true));
    assert!(app.screen().player.has_lyrics);
    app.send(Intent::SetLyricsOpen(true));
    assert_eq!(app.screen().lyrics.active, Some(0));
    app.wait(Duration::from_millis(2_490));
    assert_eq!(app.screen().lyrics.active, Some(0));
    app.wait(Duration::from_millis(20));
    assert_eq!(app.screen().lyrics.active, Some(1), "not a second late");
}

#[test]
fn a_track_without_lyrics_does_not_offer_them() {
    let mut app = on_speaker("a");
    app.send(Intent::PlayRow(0));
    app.send(Intent::SetPlayerOpen(true));
    assert!(!app.screen().player.has_lyrics);
}

#[test]
fn lyrics_that_failed_can_be_tried_again_where_they_are() {
    let mut app = on_speaker("a b");
    app.outside.catalog.add_lyrics("b".into(), Lyrics::unsynced(["la"], "Test"));
    app.send(Intent::PlayRow(0));
    app.send(Intent::SetPlayerOpen(true));
    app.send(Intent::SetLyricsOpen(true));
    app.outside.catalog.script.fail_once(CatalogCall::Lyrics, PortError::Offline);
    app.send(Intent::Next);
    assert_eq!(app.screen().lyrics.busy, BusyState::Failed(PortError::Offline));
    app.send(Intent::Refresh);
    let lyrics = app.screen().lyrics;
    assert_eq!((lyrics.busy, &*lyrics.lines), (BusyState::Ready, &["la".into()][..]));
}

#[test]
fn the_heart_of_the_notification_likes_the_current_track() {
    let mut app = in_app("a");
    app.send(Intent::PlayRow(0));
    app.engine.start();
    app.settle();
    app.send(Intent::Media(MediaCommand::ToggleLike));
    assert!(app.outside.account.holds(&sample::track("a").uri()));
    app.send(Intent::Tick);
    assert!(app.outside.media_session.shown().unwrap().liked);
}

#[test]
fn the_sleep_timer_counts_down_in_minutes() {
    let mut app = on_speaker("a b c d e f g");
    app.send(Intent::PlayRow(0));
    app.send(Intent::ShowSleepTimer);
    app.send(Intent::SetSleepTimer(Some(Duration::from_mins(15))));
    assert!(app.screen().sheet.is_none());
    app.send(Intent::Tick);
    assert_eq!(app.screen().player.sleep_minutes, Some(15));
    app.wait(Duration::from_secs(61));
    assert_eq!(app.screen().player.sleep_minutes, Some(14));
    app.send(Intent::SetSleepTimer(None));
    app.send(Intent::Tick);
    assert_eq!(app.screen().player.sleep_minutes, None);
}

#[test]
fn devices_are_listed_with_sillon_when_it_can_play() {
    let mut app = App::in_app({
        let outside = Outside::default();
        outside.speakers.add_device(sample::device("kitchen"));
        publish_album(&outside, "x", "a b");
        outside
    });
    app.send(Intent::Open(Route::Album("x".into())));
    app.send(Intent::PlayRow(0));
    app.send(Intent::ShowDevices);
    assert_eq!(app.sheet(), SheetView::Devices);
    let devices = app.screen().devices;
    assert_eq!((devices.here, devices.devices.len()), (Some(true), 1));
    assert!(!devices.devices[0].active);

    app.send(Intent::SelectDevice("kitchen".into()));
    assert!(app.screen().sheet.is_none());
    assert_eq!(app.screen().devices.here, Some(false));
    assert!(app.screen().devices.devices[0].active);
    app.send(Intent::PlayHere);
    assert_eq!(app.screen().devices.here, Some(true));
}

#[test]
fn devices_that_failed_can_be_tried_again_in_their_sheet() {
    let mut app = App::signed_in(Outside::default());
    app.outside.speakers.fail_next(PortError::Offline);
    app.send(Intent::ShowDevices);
    assert_eq!(app.screen().devices.busy, BusyState::Failed(PortError::Offline));
    app.send(Intent::Refresh);
    assert_eq!(app.sheet(), SheetView::Devices);
    assert_eq!(app.screen().devices.devices.len(), 1);
}

#[test]
fn a_restored_queue_shows_where_it_came_from() {
    let mut app = in_app("a b");
    app.send(Intent::PlayRow(1));
    app.engine.start();
    app.settle();
    app.send(Intent::TogglePlay);
    let player = app.restart().screen().player;
    assert_eq!((&*player.title, player.status), ("Track b", PlaybackStatus::Paused));
    assert_eq!(player.uri, Some(MediaUri::Track("b".into())));
}

#[test]
fn rows_keep_their_order_when_shuffled() {
    let mut app = in_app("a b c d");
    app.send(Intent::PlayAll { uri: None, shuffled: Some(true) });
    let screen = app.screen();
    assert!(screen.player.shuffled);
    assert_eq!(titles(&screen.collection.tracks), ["Track a", "Track b", "Track c", "Track d"]);
}
