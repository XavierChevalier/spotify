use proptest::prelude::*;
use serde_json::{Value, json};
use sillon_application::ports::{PlaylistEditor, PortError};
use sillon_domain::MediaUri;

use crate::support::{
    Answer,
    json::{self, entry, episode, last_page, local_file, page},
    service,
};

fn tracks(count: usize) -> Vec<MediaUri> {
    (0..count).map(|i| MediaUri::Track(format!("t{i}").as_str().into())).collect()
}

#[test]
fn a_new_playlist_is_private_and_returned() {
    let mut answer = json::playlist("p");
    answer["name"] = "Dusk".into();
    let (server, client) = service([Answer::json(&answer), Answer::json(&answer)]);
    let playlist = client.create("Dusk", "Slow songs").unwrap();
    assert_eq!((playlist.id.as_str(), playlist.name.as_ref()), ("p", "Dusk"));
    assert_eq!(server.lines(), ["POST /me/playlists"]);
    let body = server.only().json();
    assert_eq!(body, json!({ "name": "Dusk", "description": "Slow songs", "public": false }));

    // The service has no use for an empty description.
    client.create("Dusk", "").unwrap();
    assert_eq!(server.seen()[1].json(), json!({ "name": "Dusk", "public": false }));
}

#[test]
fn details_are_replaced() {
    let (server, client) = service([Answer::status(200)]);
    client.update_details(&"p".into(), "Dawn", "").unwrap();
    assert_eq!(server.lines(), ["PUT /playlists/p"]);
    assert_eq!(server.only().json(), json!({ "name": "Dawn", "description": "" }));
}

#[test]
fn tracks_are_appended_and_removed_a_hundred_at_a_time() {
    let done = || Answer::json(&json!({ "snapshot_id": "2" }));
    let (server, client) = service([done(), done(), done(), done()]);
    client.append(&"p".into(), &tracks(101)).unwrap();
    client.remove(&"p".into(), &tracks(101)).unwrap();

    let seen = server.seen();
    let added: Vec<_> = seen[..2].iter().map(|r| r.json()["uris"].clone()).collect();
    assert_eq!(added[0].as_array().unwrap().len(), 100);
    assert_eq!(added[1], json!(["spotify:track:t100"]));
    let removed: Vec<_> = seen[2..].iter().map(|r| r.json()["items"].clone()).collect();
    assert_eq!(removed[0].as_array().unwrap().len(), 100);
    assert_eq!(removed[1], json!([{ "uri": "spotify:track:t100" }]));
    let line = "/playlists/p/items";
    let expected = ["POST", "POST", "DELETE", "DELETE"].map(|method| format!("{method} {line}"));
    assert_eq!(server.lines(), expected);
}

#[test]
fn appending_is_never_repeated_after_a_failure() {
    let (server, client) = service([Answer::status(500), Answer::status(200)]);
    assert!(client.append(&"p".into(), &tracks(1)).is_err());
    assert_eq!(server.seen().len(), 1);
}

/// Moves a track in a playlist with this content; returns `(range_start, insert_before)`.
fn moved(content: &[Value], from: usize, to: usize) -> Result<(usize, usize), PortError> {
    let content: Vec<_> = content.iter().map(entry).collect();
    let (server, client) = service([
        Answer::json(&last_page(&content, content.len())),
        Answer::json(&json!({ "snapshot_id": "2" })),
    ]);
    client.move_track(&"p".into(), from, to)?;
    let seen = server.seen();
    assert_eq!(seen[1].line(), "PUT /playlists/p/items");
    let body = seen[1].json();
    assert_eq!(body["range_length"], 1);
    let index = |name: &str| body[name].as_u64().unwrap() as usize;
    Ok((index("range_start"), index("insert_before")))
}

#[test]
fn a_track_is_moved_among_the_entries_the_user_does_not_see() {
    // Seen by the user: a, b, c.
    let content = [
        episode("e"),
        json::track("a"),
        Value::Null,
        json::track("b"),
        local_file("l"),
        json::track("c"),
    ];
    assert_eq!(moved(&content, 2, 0), Ok((5, 1)));
    assert_eq!(moved(&content, 0, 1), Ok((1, 4)));
    assert_eq!(moved(&content, 0, 2), Ok((1, 6)));
}

#[test]
fn a_position_past_the_end_moves_nothing() {
    let content = [json::track("a"), json::track("b")];
    assert_eq!(moved(&content, 0, 2), Err(PortError::NotFound));
    assert_eq!(moved(&content, 2, 0), Err(PortError::NotFound));
}

#[test]
fn moving_a_track_onto_itself_sends_nothing() {
    let (server, client) = service([]);
    assert_eq!(client.move_track(&"p".into(), 3, 3), Ok(()));
    assert!(server.seen().is_empty());
}

#[test]
fn only_the_pages_needed_for_a_move_are_read() {
    let first = || Answer::json(&page(&[entry(&json::track("a")), entry(&json::track("b"))], 900));
    let (server, client) = service([first(), Answer::status(200)]);
    client.move_track(&"p".into(), 1, 0).unwrap();
    assert_eq!(server.seen().len(), 2);

    let (server, client) = service([first(), first(), Answer::status(200)]);
    client.move_track(&"p".into(), 0, 2).unwrap();
    assert_eq!(server.seen()[2].json()["insert_before"], 3);
}

#[test]
fn a_move_is_never_repeated_after_a_failure() {
    let first = last_page(&[entry(&json::track("a")), entry(&json::track("b"))], 2);
    let (server, client) =
        service([Answer::json(&first), Answer::status(500), Answer::status(200)]);
    assert!(client.move_track(&"p".into(), 1, 0).is_err());
    assert_eq!(server.seen().len(), 2);
}

proptest! {
    // Each case is two exchanges with a real server.
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn the_moved_track_ends_up_where_asked(
        hidden in prop::collection::vec(any::<bool>(), 2..12),
        from in 0usize..12,
        to in 0usize..12,
    ) {
        let content: Vec<_> = hidden
            .iter()
            .enumerate()
            .map(|(i, hidden)| (*hidden, format!("t{i}")))
            .collect();
        let seen_by_the_user = |content: &[(bool, String)]| -> Vec<String> {
            content.iter().filter(|(hidden, _)| !hidden).map(|(_, id)| id.clone()).collect()
        };
        let mut expected = seen_by_the_user(&content);
        prop_assume!(from != to && from < expected.len() && to < expected.len());

        let items: Vec<_> = content
            .iter()
            .map(|(hidden, id)| if *hidden { episode(id) } else { json::track(id) })
            .collect();
        let (range_start, insert_before) = moved(&items, from, to).unwrap();

        // What the service does with the two positions, both counted before the move.
        let mut after = content;
        let item = after.remove(range_start);
        after.insert(insert_before - usize::from(insert_before > range_start), item);

        let track = expected.remove(from);
        expected.insert(to, track);
        prop_assert_eq!(seen_by_the_user(&after), expected);
    }
}
