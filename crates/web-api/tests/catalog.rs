use std::sync::Arc;

use serde_json::{Value, json};
use sillon_application::{
    ports::{Catalog, PortError, SearchPage, SearchResults},
    testing::sample,
};
use sillon_domain::{Album, AlbumKind, Track, UserRef};

use crate::support::{
    Answer,
    json::{self, entry, last_page, page},
    service,
};

fn ids(tracks: &[Track]) -> Vec<&str> {
    tracks.iter().map(|track| track.id.as_str()).collect()
}

// --- Search --------------------------------------------------------------------------------

#[test]
fn search_asks_for_ten_items_of_each_kind() {
    let (server, client) = service([Answer::json(&json!({}))]);
    client.search("été & co", SearchPage(2)).unwrap();
    assert_eq!(
        server.lines(),
        [
            "GET /search?q=été & co&type=track,artist,album,playlist&market=from_token&limit=10&offset=20"
        ]
    );
}

#[test]
fn search_returns_every_kind_and_skips_holes() {
    let (_server, client) = service([Answer::json(&json!({
        "tracks": last_page(&[json::track("t"), Value::Null], 2),
        "artists": last_page(&[json::artist("r")], 1),
        "albums": last_page(&[json::album("b")], 1),
        "playlists": last_page(&[Value::Null, json::playlist("p")], 2),
    }))]);
    let expected = SearchResults {
        tracks: vec![sample::track("t")],
        artists: vec![sample::artist("r")],
        albums: vec![sample::album("b")],
        playlists: vec![sample::playlist("p")],
    };
    assert_eq!(client.search("x", SearchPage(0)), Ok(expected));
}

#[test]
fn a_search_the_service_would_refuse_is_empty_without_asking() {
    let (server, client) = service([]);
    for (query, page) in [("  ", 0), ("x", 101), ("x", u16::MAX)] {
        assert_eq!(client.search(query, SearchPage(page)), Ok(SearchResults::default()));
    }
    assert!(server.seen().is_empty());
}

#[test]
fn the_last_page_of_a_search_starts_at_one_thousand() {
    let (server, client) = service([Answer::json(&json!({}))]);
    client.search("x", SearchPage(100)).unwrap();
    assert!(server.only().query.contains(&("offset".into(), "1000".into())));
}

// --- Track ---------------------------------------------------------------------------------

#[test]
fn a_track_is_read_with_all_its_fields() {
    let mut answer = json::track("a");
    answer["disc_number"] = 2.into();
    answer["track_number"] = 7.into();
    answer["explicit"] = true.into();
    let (server, client) = service([Answer::json(&answer)]);
    let expected = Track { disc: 2, number: 7, explicit: true, ..sample::track("a") };
    assert_eq!(client.track(&"a".into()), Ok(expected));
    assert_eq!(server.lines(), ["GET /tracks/a?market=from_token"]);
}

#[test]
fn a_track_is_playable_unless_the_service_says_otherwise() {
    for (fields, playable) in [
        (json!({}), true),
        (json!({ "is_playable": null }), true),
        (json!({ "is_playable": false }), false),
        (json!({ "restrictions": { "reason": "market" } }), false),
        (json!({ "is_playable": true, "restrictions": { "reason": "explicit" } }), false),
    ] {
        let mut answer = json::track("a");
        answer.as_object_mut().unwrap().remove("is_playable");
        answer.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        let (_server, client) = service([Answer::json(&answer)]);
        assert_eq!(client.track(&"a".into()).unwrap().playable, playable, "{fields}");
    }
}

#[test]
fn a_track_with_only_the_essential_is_accepted() {
    let (_server, client) = service([Answer::json(&json!({ "id": "a", "name": "Alone" }))]);
    let track = client.track(&"a".into()).unwrap();
    assert_eq!((track.title.as_ref(), track.artists.len(), track.playable), ("Alone", 0, true));
}

// --- Album ---------------------------------------------------------------------------------

#[test]
fn an_album_gives_its_tracks_the_album_they_lack_in_playing_order() {
    let mut answer = json::album("b");
    let tracks =
        [json::album_track("z", 2, 1), json::album_track("y", 1, 2), json::album_track("x", 1, 1)];
    answer["tracks"] = last_page(&tracks, 3);
    let (server, client) = service([Answer::json(&answer)]);
    let detail = client.album(&"b".into()).unwrap();
    assert_eq!(server.lines(), ["GET /albums/b?market=from_token"]);
    assert_eq!(detail.album, sample::album("b"));
    assert_eq!(ids(&detail.tracks), ["x", "y", "z"]);
    let expected = Track { album: detail.album.reference(), ..sample::track("x") };
    assert_eq!(detail.tracks[0], expected);
}

#[test]
fn a_long_album_is_read_to_its_end() {
    let mut answer = json::album("b");
    let track = |number: u16| json::album_track(&format!("t{number}"), 1, number);
    answer["tracks"] = page(&[track(1), track(2)], 5);
    let (server, client) = service([
        Answer::json(&answer),
        Answer::json(&page(&[track(3), track(4)], 5)),
        Answer::json(&last_page(&[track(5)], 5)),
    ]);
    let detail = client.album(&"b".into()).unwrap();
    assert_eq!(ids(&detail.tracks), ["t1", "t2", "t3", "t4", "t5"]);
    assert!(detail.tracks.iter().all(|track| track.album == detail.album.reference()));
    assert_eq!(
        server.lines()[1..],
        [
            "GET /albums/b/tracks?market=from_token&limit=50&offset=2",
            "GET /albums/b/tracks?market=from_token&limit=50&offset=4",
        ]
    );
}

#[test]
fn an_album_without_its_first_page_is_read_from_the_start() {
    let first = last_page(&[json::album_track("x", 1, 1)], 1);
    let (server, client) = service([Answer::json(&json::album("b")), Answer::json(&first)]);
    assert_eq!(ids(&client.album(&"b".into()).unwrap().tracks), ["x"]);
    assert_eq!(server.lines()[1], "GET /albums/b/tracks?market=from_token&limit=50&offset=0");
}

#[test]
fn album_kinds_and_dates_are_understood_or_left_out() {
    let read = |field: &str, value: Value| {
        let mut answer = json::album("b");
        answer[field] = value;
        answer["tracks"] = last_page(&[], 0);
        let (_server, client) = service([Answer::json(&answer)]);
        client.album(&"b".into()).unwrap().album
    };
    for (text, kind) in [
        ("album", AlbumKind::Album),
        ("single", AlbumKind::Single),
        ("compilation", AlbumKind::Compilation),
        ("hologram", AlbumKind::Album),
    ] {
        assert_eq!(read("album_type", text.into()).kind, kind, "{text}");
    }
    for (date, year) in [
        (json!("1981-12-05"), Some(1981)),
        (json!("1981"), Some(1981)),
        (json!("0000"), None),
        (json!(""), None),
        (json!("été 1981"), None),
        (Value::Null, None),
    ] {
        assert_eq!(read("release_date", date.clone()).release_year, year, "{date}");
    }
    assert!(read("images", Value::Null).artwork.is_empty());
}

// --- Artist --------------------------------------------------------------------------------

fn release(id: &str, title: &str, date: &str, tracks: u32) -> Value {
    let mut album = json::album(id);
    album["name"] = title.into();
    album["release_date"] = date.into();
    album["total_tracks"] = tracks.into();
    album
}

fn album_ids(albums: &[Album]) -> Vec<&str> {
    albums.iter().map(|album| album.id.as_str()).collect()
}

#[test]
fn an_artist_comes_with_every_album_newest_first() {
    let first =
        page(&[release("old", "Old", "2001", 9), release("new", "New", "2020-05-02", 9)], 3);
    let second = last_page(&[release("mid", "Mid", "2020-05-01", 9)], 3);
    let (server, client) =
        service([Answer::json(&json::artist("r")), Answer::json(&first), Answer::json(&second)]);
    let detail = client.artist(&"r".into()).unwrap();
    assert_eq!(detail.artist, sample::artist("r"));
    assert_eq!(album_ids(&detail.albums), ["new", "mid", "old"]);
    assert_eq!(
        server.lines(),
        [
            "GET /artists/r",
            "GET /artists/r/albums?include_groups=album,single&market=from_token&limit=50&offset=0",
            "GET /artists/r/albums?include_groups=album,single&market=from_token&limit=50&offset=2",
        ]
    );
}

#[test]
fn editions_of_one_album_are_shown_once_by_the_most_complete() {
    let albums = [
        release("single", "Blue Hour", "2020-03-01", 1),
        release("full", "BLUE  HOUR", "2020-02-01", 12),
        release("copy", "Blue hour", "2020-01-01", 12),
        release("reissue", "Blue Hour", "2024", 12),
        // Titles without a letter are not all the same title.
        release("dots", "...", "2010", 5),
        release("marks", "???", "2010", 5),
    ];
    let (_server, client) =
        service([Answer::json(&json::artist("r")), Answer::json(&last_page(&albums, 6))]);
    let detail = client.artist(&"r".into()).unwrap();
    assert_eq!(album_ids(&detail.albums), ["reissue", "full", "dots", "marks"]);
}

// --- Playlist ------------------------------------------------------------------------------

#[test]
fn a_playlist_is_read_with_the_current_and_the_former_field_names() {
    let track = json::track("a");
    for (content, name) in [("items", "item"), ("tracks", "track")] {
        let mut answer = json::playlist("p");
        answer[content] = last_page(&[json!({ name: track })], 1);
        let (server, client) = service([Answer::json(&answer)]);
        let detail = client.playlist(&"p".into()).unwrap();
        assert_eq!(detail.tracks, Some(vec![sample::track("a")]), "{content}");
        assert_eq!(detail.playlist.total_tracks, 1);
        assert_eq!(server.lines(), ["GET /playlists/p?market=from_token"]);
    }
}

#[test]
fn both_field_names_at_once_are_accepted() {
    let mut answer = json::playlist("p");
    let content = last_page(&[json!({ "item": json::track("a"), "track": json::track("a") })], 1);
    answer["items"] = content.clone();
    answer["tracks"] = content;
    let (_server, client) = service([Answer::json(&answer)]);
    assert_eq!(client.playlist(&"p".into()).unwrap().tracks, Some(vec![sample::track("a")]));
}

#[test]
fn a_long_playlist_is_read_to_its_end_without_what_sillon_cannot_play() {
    let mut answer = json::playlist("p");
    let first = [
        entry(&json::track("a")),
        entry(&json::episode("e")),
        entry(&Value::Null),
        entry(&json::local_file("l")),
    ];
    answer["items"] = page(&first, 6);
    let second = [Value::Null, json!({ "track": json::track("b") })];
    let (server, client) = service([Answer::json(&answer), Answer::json(&last_page(&second, 6))]);
    let detail = client.playlist(&"p".into()).unwrap();
    assert_eq!(ids(&detail.tracks.unwrap()), ["a", "b"]);
    assert_eq!(detail.playlist.total_tracks, 6);
    // Skipped entries still count in the position.
    assert_eq!(server.lines()[1], "GET /playlists/p/items?market=from_token&limit=50&offset=4");
}

#[test]
fn the_hidden_content_of_other_peoples_playlists_is_not_an_error() {
    // No content at all, or only its size.
    for content in [Value::Null, json!({ "href": "https://api.test", "total": 40 })] {
        let mut answer = json::playlist("p");
        answer["items"] = content.clone();
        let (_server, client) = service([Answer::json(&answer)]);
        let detail = client.playlist(&"p".into()).unwrap();
        assert_eq!(detail.tracks, None, "{content}");
        assert_eq!(detail.playlist.total_tracks, content["total"].as_u64().unwrap_or(0) as u32);
    }
    // Refused further on.
    for status in [403, 404] {
        let mut answer = json::playlist("p");
        answer["items"] = page(&[entry(&json::track("a"))], 2);
        let (_server, client) = service([Answer::json(&answer), Answer::refusal(status, None)]);
        assert_eq!(client.playlist(&"p".into()).unwrap().tracks, None, "{status}");
    }
}

#[test]
fn a_playlist_that_fails_to_load_is_an_error() {
    let (_server, client) = service([Answer::refusal(404, None)]);
    assert_eq!(client.playlist(&"p".into()), Err(PortError::NotFound));

    let mut answer = json::playlist("p");
    answer["items"] = page(&[entry(&json::track("a"))], 2);
    let (_server, client) =
        service([Answer::json(&answer), Answer::refusal(429, None).header("Retry-After", "9")]);
    assert!(matches!(client.playlist(&"p".into()), Err(PortError::RateLimited { .. })));
}

#[test]
fn a_listing_that_announces_more_but_gives_nothing_ends() {
    let mut answer = json::playlist("p");
    answer["items"] = page(&[entry(&json::track("a"))], 9);
    let (_server, client) = service([Answer::json(&answer), Answer::json(&page(&[], 9))]);
    assert_eq!(ids(&client.playlist(&"p".into()).unwrap().tracks.unwrap()), ["a"]);
}

#[test]
fn a_playlist_without_its_optional_fields_is_accepted() {
    let answer =
        json!({ "id": "p", "name": "Bare", "owner": { "id": "bo", "display_name": null } });
    let (_server, client) = service([Answer::json(&answer)]);
    let playlist = client.playlist(&"p".into()).unwrap().playlist;
    // The identifier stands in for a missing name.
    assert_eq!(playlist.owner, UserRef { id: "bo".into(), name: "bo".into() });
    assert!(playlist.artwork.is_empty() && playlist.snapshot.is_empty());
}

#[test]
fn a_description_is_plain_text() {
    for (html, text) in [
        ("Rock &amp; roll &#x27;n&#39; &quot;more&quot;", "Rock & roll 'n' \"more\""),
        ("Made by <a href=\"spotify:user:bo\">Bo</a>.", "Made by Bo."),
        ("I &lt;3 this &#x1F3B5;", "I <3 this 🎵"),
        ("5 < 6 & 7; &nope; &#xZZ; &#1114112; &", "5 < 6 & 7; &nope; &#xZZ; &#1114112; &"),
        ("&amp;lt;", "&lt;"),
        ("unclosed <a href", "unclosed <a href"),
    ] {
        let mut answer = json::playlist("p");
        answer["description"] = html.into();
        let (_server, client) = service([Answer::json(&answer)]);
        let playlist = client.playlist(&"p".into()).unwrap().playlist;
        assert_eq!(playlist.description, Arc::from(text), "{html}");
    }
}
