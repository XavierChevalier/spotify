use std::time::Duration;

use serde_json::{Value, json};
use sillon_application::{
    ports::{PlayRequest, PortError, RemotePlayer, RemoteState},
    testing::sample,
};
use sillon_domain::{Device, DeviceKind, MediaUri, PlayContext, RepeatMode, TrackId};

use crate::support::{Answer, TestServer, json, service};

fn device(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Device {id}"), "type": "Speaker", "is_active": true,
        "is_restricted": false, "is_private_session": false, "volume_percent": 50,
    })
}

fn state() -> Value {
    json!({
        "device": device("d"),
        "repeat_state": "context",
        "shuffle_state": true,
        "context": { "uri": "spotify:album:b", "type": "album" },
        "timestamp": 1_767_225_600_000_u64,
        "progress_ms": 61_500,
        "is_playing": true,
        "item": json::track("a"),
        "currently_playing_type": "track",
        "actions": { "disallows": {} },
    })
}

fn read(change: impl FnOnce(&mut Value)) -> RemoteState {
    let mut answer = state();
    change(&mut answer);
    let (_server, client) = service([Answer::json(&answer)]);
    client.state().unwrap().unwrap()
}

// --- Reading -------------------------------------------------------------------------------

#[test]
fn the_state_of_the_player_is_read_in_full() {
    let (server, client) = service([Answer::json(&state())]);
    let expected = RemoteState {
        device: sample::device("d"),
        track: Some(sample::track("a")),
        context: Some(PlayContext::Album("b".into())),
        position: Duration::from_millis(61_500),
        playing: true,
        shuffle: true,
        repeat: RepeatMode::All,
    };
    assert_eq!(client.state(), Ok(Some(expected)));
    assert_eq!(server.lines(), ["GET /me/player?market=from_token"]);
}

#[test]
fn nothing_active_is_not_an_error() {
    let (_server, client) =
        service([Answer::status(204), Answer::json(&json!({ "device": null }))]);
    assert_eq!(client.state(), Ok(None));
    assert_eq!(client.state(), Ok(None));
}

#[test]
fn repeat_modes_and_contexts_are_understood_or_left_out() {
    for (text, mode) in [
        ("off", RepeatMode::Off),
        ("context", RepeatMode::All),
        ("track", RepeatMode::One),
        ("spiral", RepeatMode::Off),
    ] {
        assert_eq!(read(|state| state["repeat_state"] = text.into()).repeat, mode, "{text}");
    }
    for (uri, context) in [
        ("spotify:playlist:p", Some(PlayContext::Playlist("p".into()))),
        ("spotify:user:bo:playlist:p", Some(PlayContext::Playlist("p".into()))),
        ("spotify:artist:r", Some(PlayContext::Artist("r".into()))),
        ("spotify:user:bo:collection", Some(PlayContext::LikedTracks)),
        ("spotify:show:s", None),
        ("", None),
    ] {
        assert_eq!(read(|state| state["context"]["uri"] = uri.into()).context, context, "{uri}");
    }
    assert_eq!(read(|state| state["context"] = Value::Null).context, None);
}

#[test]
fn a_player_busy_with_something_else_has_no_track() {
    assert_eq!(read(|state| state["item"] = json::episode("e")).track, None);
    assert_eq!(read(|state| state["item"] = Value::Null).track, None);
}

#[test]
fn devices_that_cannot_be_controlled_are_left_out() {
    let mut nameless = device("n");
    nameless["id"] = Value::Null;
    let mut restricted = device("r");
    restricted["is_restricted"] = true.into();
    let answer = json!({ "devices": [device("d"), nameless, restricted, null] });
    let (server, client) = service([Answer::json(&answer)]);
    assert_eq!(client.devices(), Ok(vec![sample::device("d")]));
    assert_eq!(server.lines(), ["GET /me/player/devices"]);
}

#[test]
fn a_device_is_described() {
    let read = |fields: Value| {
        let mut answer = device("d");
        answer.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        let (_server, client) = service([Answer::json(&json!({ "devices": [answer] }))]);
        client.devices().unwrap().remove(0)
    };
    for (text, kind) in [
        ("Smartphone", DeviceKind::Phone),
        ("Tablet", DeviceKind::Phone),
        ("Computer", DeviceKind::Computer),
        ("Speaker", DeviceKind::Speaker),
        ("AVR", DeviceKind::Speaker),
        ("AudioDongle", DeviceKind::Speaker),
        ("CastAudio", DeviceKind::Speaker),
        ("TV", DeviceKind::Tv),
        ("Tv", DeviceKind::Tv),
        ("STB", DeviceKind::Tv),
        ("CastVideo", DeviceKind::Tv),
        ("GameConsole", DeviceKind::Tv),
        ("Automobile", DeviceKind::Car),
        ("Teapot", DeviceKind::Other),
    ] {
        assert_eq!(read(json!({ "type": text })).kind, kind, "{text}");
    }
    let fields = json!({ "is_active": false, "volume_percent": null, "type": null });
    let expected =
        Device { active: false, volume: None, kind: DeviceKind::Other, ..sample::device("d") };
    assert_eq!(read(fields), expected);
    assert_eq!(read(json!({ "volume_percent": 130 })).volume, Some(100));
}

#[test]
fn the_player_may_be_on_a_device_without_an_identifier() {
    let state = read(|state| state["device"]["id"] = Value::Null);
    assert_eq!((state.device.id.as_str(), state.device.name.as_ref()), ("", "Device d"));
}

#[test]
fn upcoming_tracks_skip_podcasts() {
    let queue = [json::track("a"), json::episode("e"), json::track("b")];
    let answer = json!({ "currently_playing": json::track("x"), "queue": queue });
    let (server, client) = service([Answer::json(&answer), Answer::status(204)]);
    assert_eq!(client.upcoming(), Ok(sample::tracks("a b")));
    assert_eq!(client.upcoming(), Ok(vec![]));
    assert_eq!(server.lines()[0], "GET /me/player/queue");
}

// --- Commands ------------------------------------------------------------------------------

/// Runs a command on a player that accepts it and returns the only request, as `line body`.
fn sent(command: impl FnOnce(&dyn RemotePlayer) -> Result<(), PortError>) -> String {
    let (server, client) = service([Answer::status(204)]);
    command(&client).unwrap();
    let request = server.only();
    format!("{} {}", request.line(), request.body)
}

#[test]
fn simple_commands_use_the_documented_addresses() {
    assert_eq!(sent(|p| p.resume()), "PUT /me/player/play {}");
    assert_eq!(sent(|p| p.pause()), "PUT /me/player/pause {}");
    assert_eq!(sent(|p| p.next()), "POST /me/player/next {}");
    assert_eq!(sent(|p| p.previous()), "POST /me/player/previous {}");
    assert_eq!(
        sent(|p| p.seek(Duration::from_millis(1_234))),
        "PUT /me/player/seek?position_ms=1234 {}"
    );
    assert_eq!(sent(|p| p.set_shuffle(true)), "PUT /me/player/shuffle?state=true {}");
    assert_eq!(sent(|p| p.set_volume(42)), "PUT /me/player/volume?volume_percent=42 {}");
    assert_eq!(sent(|p| p.set_volume(200)), "PUT /me/player/volume?volume_percent=100 {}");
    for (mode, name) in
        [(RepeatMode::Off, "off"), (RepeatMode::All, "context"), (RepeatMode::One, "track")]
    {
        assert_eq!(
            sent(|p| p.set_repeat(mode)),
            format!("PUT /me/player/repeat?state={name} {{}}")
        );
    }
    assert_eq!(
        sent(|p| p.transfer(&"d".into(), true)),
        r#"PUT /me/player {"device_ids":["d"],"play":true}"#
    );
    assert_eq!(
        sent(|p| p.enqueue(&MediaUri::Track("a".into()))),
        "POST /me/player/queue?uri=spotify:track:a {}"
    );
}

#[test]
fn a_command_ignores_what_the_service_says_when_it_works() {
    let (_server, client) = service([Answer::status(200).body("Zm9vYmFy")]);
    assert_eq!(client.pause(), Ok(()));
}

#[test]
fn only_tracks_can_be_queued() {
    let (server, client) = service([]);
    assert_eq!(client.enqueue(&MediaUri::Album("b".into())), Err(PortError::Unsupported));
    assert!(server.seen().is_empty());
}

fn request(context: PlayContext, tracks: usize, start: Option<&str>) -> PlayRequest {
    PlayRequest {
        context,
        tracks: (0..tracks).map(|i| TrackId::from(format!("t{i}").as_str())).collect(),
        start: start.map(Into::into),
        position: Duration::from_secs(3),
    }
}

fn play(request: &PlayRequest) -> Value {
    let (server, client): (TestServer, _) = service([Answer::status(204)]);
    client.play(request).unwrap();
    assert_eq!(server.lines(), ["PUT /me/player/play"]);
    server.only().json()
}

#[test]
fn a_context_with_a_page_is_played_as_a_whole() {
    let album = || PlayContext::Album("b".into());
    let offset = json!({ "uri": "spotify:track:t1" });
    assert_eq!(
        play(&request(album(), 3, Some("t1"))),
        json!({ "context_uri": "spotify:album:b", "offset": offset, "position_ms": 3000 })
    );
    assert_eq!(
        play(&request(PlayContext::Playlist("p".into()), 0, None)),
        json!({ "context_uri": "spotify:playlist:p", "position_ms": 3000 })
    );
}

#[test]
fn an_artist_is_played_as_a_whole_unless_a_track_is_chosen() {
    let artist = || PlayContext::Artist("r".into());
    assert_eq!(play(&request(artist(), 2, None))["context_uri"], "spotify:artist:r");
    // The service refuses an offset in the context of an artist.
    let body = play(&request(artist(), 2, Some("t1")));
    assert_eq!(body["uris"], json!(["spotify:track:t1"]));
    assert_eq!(body.get("context_uri"), None);
}

#[test]
fn a_plain_list_is_played_from_its_start_track_a_hundred_at_most() {
    let body = play(&request(PlayContext::LikedTracks, 150, Some("t20")));
    let uris = body["uris"].as_array().unwrap();
    assert_eq!(uris.len(), 100);
    assert_eq!((&uris[0], &uris[99]), (&json!("spotify:track:t20"), &json!("spotify:track:t119")));
    assert_eq!(body["offset"], json!({ "uri": "spotify:track:t20" }));

    let body = play(&request(PlayContext::Tracks, 3, None));
    assert_eq!(body["uris"].as_array().unwrap().len(), 3);
    assert_eq!(body.get("offset"), None);
}

#[test]
fn a_start_track_alone_is_enough() {
    let body = play(&request(PlayContext::Radio("s".into()), 0, Some("a")));
    assert_eq!(body["uris"], json!(["spotify:track:a"]));
}

#[test]
fn a_request_without_anything_to_play_is_refused() {
    let (server, client) = service([]);
    let result = client.play(&request(PlayContext::Tracks, 0, None));
    assert!(matches!(result, Err(PortError::Protocol(_))));
    assert!(server.seen().is_empty());
}
