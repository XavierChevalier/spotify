use serde_json::{Value, json};
use sillon_application::{
    ports::{Cursor, History, Page, PortError, RemoteLibrary, TimeRange},
    testing::sample,
};
use sillon_domain::{MediaUri, UserProfile};

use crate::support::{
    Answer,
    json::{self, last_page, page},
    service,
};

fn uris(count: usize) -> Vec<MediaUri> {
    (0..count).map(|i| MediaUri::Track(format!("t{i}").as_str().into())).collect()
}

fn next<T>(page: &Page<T>) -> Option<&str> {
    page.next.as_ref().map(|cursor| cursor.0.as_str())
}

#[test]
fn the_profile_falls_back_on_the_identifier_for_a_name() {
    let picture = json!({ "url": "https://img.test/me", "width": null, "height": null });
    let full = json!({ "id": "me", "display_name": "Me", "images": [picture] });
    let bare = json!({ "id": "me", "display_name": null });
    let (server, client) = service([Answer::json(&full), Answer::json(&bare)]);

    let profile = client.profile().unwrap();
    assert_eq!(profile.name.as_ref(), "Me");
    assert_eq!(profile.artwork.url_for(100).unwrap().as_ref(), "https://img.test/me");
    let expected = UserProfile { name: "me".into(), ..sample::user() };
    assert_eq!(client.profile(), Ok(expected));
    assert_eq!(server.lines(), ["GET /me", "GET /me"]);
}

#[test]
fn liked_tracks_are_read_page_by_page() {
    let liked = |id| json!({ "added_at": "2026-01-01T00:00:00Z", "track": json::track(id) });
    let first = page(&[liked("a"), Value::Null], 3);
    let (server, client) =
        service([Answer::json(&first), Answer::json(&last_page(&[liked("b")], 3))]);

    let first = client.liked_tracks(None).unwrap();
    assert_eq!((&first.items, first.total), (&sample::tracks("a"), Some(3)));
    let second = client.liked_tracks(first.next.as_ref()).unwrap();
    assert_eq!(second, Page { items: sample::tracks("b"), next: None, total: Some(3) });
    assert_eq!(
        server.lines(),
        [
            "GET /me/tracks?market=from_token&limit=50&offset=0",
            "GET /me/tracks?market=from_token&limit=50&offset=2",
        ]
    );
}

#[test]
fn saved_albums_are_unwrapped() {
    let saved = json!({ "added_at": "2026-01-01T00:00:00Z", "album": json::album("b") });
    let (server, client) = service([Answer::json(&page(&[saved], 9))]);
    let page = client.saved_albums(Some(&Cursor("50".into()))).unwrap();
    assert_eq!(page.items, [sample::album("b")]);
    assert_eq!(next(&page), Some("51"));
    assert_eq!(server.lines(), ["GET /me/albums?market=from_token&limit=50&offset=50"]);
}

#[test]
fn followed_artists_continue_after_the_last_one() {
    let mut following = page(&[json::artist("r")], 2);
    following["cursors"] = json!({ "after": "r" });
    let mut end = last_page(&[json::artist("s")], 2);
    end["cursors"] = json!({ "after": null });
    let (server, client) = service([
        Answer::json(&json!({ "artists": following })),
        Answer::json(&json!({ "artists": end })),
    ]);

    let first = client.followed_artists(None).unwrap();
    assert_eq!((&first.items, next(&first)), (&vec![sample::artist("r")], Some("r")));
    let second = client.followed_artists(first.next.as_ref()).unwrap();
    let expected = Page { items: vec![sample::artist("s")], next: None, total: Some(2) };
    assert_eq!(second, expected);
    assert_eq!(
        server.lines(),
        [
            "GET /me/following?type=artist&limit=50",
            "GET /me/following?type=artist&limit=50&after=r"
        ]
    );
}

#[test]
fn an_empty_page_ends_a_listing_whatever_it_announces() {
    let mut following = page(&[], 2);
    following["cursors"] = json!({ "after": "r" });
    let (_server, client) =
        service([Answer::json(&json!({ "artists": following })), Answer::json(&page(&[], 2))]);
    assert_eq!(client.followed_artists(None).unwrap().next, None);
    assert_eq!(client.liked_tracks(None).unwrap().next, None);
}

#[test]
fn the_playlists_of_the_user_are_listed_with_their_size() {
    let mut current = json::playlist("p");
    current["items"] = json!({ "href": "https://api.test", "total": 12 });
    let mut former = json::playlist("q");
    former["tracks"] = json!({ "href": "https://api.test", "total": 7 });
    let (server, client) = service([Answer::json(&last_page(&[current, former], 2))]);
    let page = client.playlists(None).unwrap();
    let sizes: Vec<_> = page.items.iter().map(|p| (p.id.as_str(), p.total_tracks)).collect();
    assert_eq!(sizes, [("p", 12), ("q", 7)]);
    assert_eq!(server.lines(), ["GET /me/playlists?limit=50&offset=0"]);
}

#[test]
fn a_cursor_from_elsewhere_is_refused() {
    let (server, client) = service([]);
    let result = client.liked_tracks(Some(&Cursor("sideways".into())));
    assert!(matches!(result, Err(PortError::Protocol(_))));
    assert!(server.seen().is_empty());
}

// --- Writing -------------------------------------------------------------------------------

#[test]
fn every_kind_is_added_and_removed_through_one_address() {
    let (server, client) = service([Answer::status(200), Answer::status(200)]);
    let uris = [
        MediaUri::Track("t".into()),
        MediaUri::Album("b".into()),
        MediaUri::Artist("r".into()),
        MediaUri::Playlist("p".into()),
    ];
    client.add(&uris).unwrap();
    client.remove(&uris).unwrap();
    let query = "uris=spotify:track:t,spotify:album:b,spotify:artist:r,spotify:playlist:p";
    assert_eq!(
        server.lines(),
        [format!("PUT /me/library?{query}"), format!("DELETE /me/library?{query}")]
    );
    for request in server.seen() {
        assert_eq!(request.json(), json!({}));
        assert_eq!(request.header("content-type"), Some("application/json"));
    }
}

#[test]
fn long_lists_are_sent_forty_at_a_time() {
    let (server, client) = service([Answer::status(200), Answer::status(200)]);
    client.add(&uris(41)).unwrap();
    let sizes: Vec<_> = server.seen().iter().map(|r| r.query[0].1.split(',').count()).collect();
    assert_eq!(sizes, [40, 1]);
}

#[test]
fn nothing_to_change_sends_nothing() {
    let (server, client) = service([]);
    assert_eq!(client.add(&[]), Ok(()));
    assert_eq!(client.remove(&[]), Ok(()));
    assert_eq!(client.contains(&[]), Ok(vec![]));
    assert!(server.seen().is_empty());
}

#[test]
fn contains_answers_in_order_across_batches() {
    let mut first = vec![false; 40];
    first[3] = true;
    let (server, client) = service([Answer::json(&json!(first)), Answer::json(&json!([true]))]);
    let answers = client.contains(&uris(41)).unwrap();
    let liked: Vec<_> = (0..41).filter(|i| answers[*i]).collect();
    assert_eq!((answers.len(), liked), (41, vec![3, 40]));
    assert_eq!(server.lines()[1], "GET /me/library/contains?uris=spotify:track:t40");
}

#[test]
fn an_answer_of_the_wrong_length_is_refused() {
    let (_server, client) = service([Answer::json(&json!([true]))]);
    assert!(matches!(client.contains(&uris(2)), Err(PortError::Protocol(_))));
}

// --- History -------------------------------------------------------------------------------

#[test]
fn recently_played_tracks_keep_their_order() {
    let play = |id| json!({ "played_at": "2026-01-01T00:00:00Z", "track": json::track(id) });
    let answer = json!({ "items": [play("b"), play("a")], "next": null, "cursors": null });
    let (server, client) = service([Answer::json(&answer)]);
    assert_eq!(client.recently_played(), Ok(sample::tracks("b a")));
    assert_eq!(server.lines(), ["GET /me/player/recently-played?limit=50"]);
}

#[test]
fn top_items_are_asked_for_the_given_period() {
    for (range, name) in [
        (TimeRange::Short, "short_term"),
        (TimeRange::Medium, "medium_term"),
        (TimeRange::Long, "long_term"),
    ] {
        let (server, client) = service([
            Answer::json(&last_page(&[json::track("a")], 1)),
            Answer::json(&last_page(&[json::artist("r")], 1)),
        ]);
        assert_eq!(client.top_tracks(range), Ok(sample::tracks("a")));
        assert_eq!(client.top_artists(range), Ok(vec![sample::artist("r")]));
        assert_eq!(
            server.lines(),
            [
                format!("GET /me/top/tracks?time_range={name}&limit=50"),
                format!("GET /me/top/artists?time_range={name}&limit=50"),
            ]
        );
    }
}
