//! An invented music service on a local port. Unlike the scripted server of `sillon-web-api`, it
//! answers by address and remembers what plays: the app decides what it asks, and when.

use std::{
    sync::{Arc, Mutex},
    thread::JoinHandle,
};

use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

pub const ACCESS_TOKEN: &str = "access-token-that-must-stay-secret";
pub const REFRESH_TOKEN: &str = "refresh-token-that-must-stay-secret";

#[derive(Default)]
struct State {
    liked: Vec<String>,
    playing: Option<String>,
    is_playing: bool,
    /// Requests that came without the right token.
    refused: usize,
}

pub struct Service {
    server: Arc<Server>,
    state: Arc<Mutex<State>>,
    thread: Option<JoinHandle<()>>,
}

impl Service {
    /// The user already likes these tracks.
    pub fn start(liked: &[&str]) -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").expect("a free local port"));
        let liked = liked.iter().map(|id| (*id).to_owned()).collect();
        let state = Arc::new(Mutex::new(State { liked, ..State::default() }));
        let thread = std::thread::spawn({
            let (server, state) = (server.clone(), state.clone());
            move || {
                for request in server.incoming_requests() {
                    answer(request, &mut state.lock().expect("no test panics here"));
                }
            }
        });
        Self { server, state, thread: Some(thread) }
    }

    pub fn address(&self) -> String {
        format!("http://{}", self.server.server_addr())
    }

    pub fn playing(&self) -> Option<(String, bool)> {
        let state = self.state.lock().expect("no test panics here");
        state.playing.clone().map(|track| (track, state.is_playing))
    }

    pub fn liked(&self) -> Vec<String> {
        self.state.lock().expect("no test panics here").liked.clone()
    }

    pub fn refused(&self) -> usize {
        self.state.lock().expect("no test panics here").refused
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(mut request: Request, state: &mut State) {
    let mut body = String::new();
    let _ = request.as_reader().read_to_string(&mut body);
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let bearer = format!("Bearer {ACCESS_TOKEN}");
    let known = request
        .headers()
        .iter()
        .any(|header| header.field.equiv("Authorization") && header.value == bearer.as_str());

    let answer = if path == "/api/token" {
        Some(json!({
            "access_token": ACCESS_TOKEN, "refresh_token": REFRESH_TOKEN,
            "token_type": "Bearer", "expires_in": 3_600, "scope": "",
        }))
    } else if known {
        let body = serde_json::from_str(&body).unwrap_or(Value::Null);
        serve(request.method(), path, query, &body, state)
    } else {
        state.refused += 1;
        let _ = request.respond(Response::empty(401));
        return;
    };
    let _ = match answer {
        Some(Value::Null) => request.respond(Response::empty(204)),
        Some(value) => {
            let json = Header::from_bytes("Content-Type", "application/json").expect("a header");
            request.respond(Response::from_string(value.to_string()).with_header(json))
        }
        None => request.respond(Response::empty(404)),
    };
}

/// `Null`: done, nothing to say. `None`: no such thing.
fn serve(
    method: &Method,
    path: &str,
    query: &str,
    body: &Value,
    state: &mut State,
) -> Option<Value> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    Some(match (method, parts.as_slice()) {
        (Method::Get, ["me"]) => json!({ "id": "me", "display_name": "Lou" }),
        (Method::Get, ["me", "tracks"]) => {
            let entry = |id: &String| json!({ "added_at": "2026-01-01T00:00:00Z", "track": track(id), "item": track(id) });
            page(state.liked.iter().map(entry).collect())
        }
        (Method::Get, ["me", "following"]) => {
            json!({ "artists": { "items": [], "next": null, "total": 0, "cursors": {} } })
        }
        (Method::Get, ["me", "player"]) => match &state.playing {
            None => Value::Null,
            Some(id) => json!({
                "device": device(), "is_playing": state.is_playing, "item": track(id),
                "progress_ms": 0, "shuffle_state": false, "repeat_state": "off", "context": null,
                "currently_playing_type": "track",
            }),
        },
        (Method::Get, ["me", "player", "devices"]) => json!({ "devices": [device()] }),
        (Method::Get, ["me", "player", "queue"]) => json!({ "queue": [] }),
        (Method::Put, ["me", "player", "play"]) => {
            if body.is_object() {
                state.playing = Some(first_track(body));
            }
            state.is_playing = true;
            Value::Null
        }
        (Method::Put, ["me", "player", "pause"]) => {
            state.is_playing = false;
            Value::Null
        }
        (Method::Put | Method::Post, ["me", "player", ..]) => Value::Null,
        (Method::Put, ["me", "library"]) => {
            for uri in uris(query, body) {
                state.liked.insert(0, uri);
            }
            Value::Null
        }
        (Method::Delete, ["me", "library"]) => {
            let gone = uris(query, body);
            state.liked.retain(|id| !gone.contains(id));
            Value::Null
        }
        (Method::Get, ["me", ..]) => page(Vec::new()),
        (Method::Get, ["albums", id]) => json!({
            "id": id, "name": format!("Album {id}"), "album_type": "album", "artists": [],
            "images": [], "release_date": "2020", "total_tracks": 2,
            "tracks": page(vec![track(&format!("{id}1")), track(&format!("{id}2"))]),
        }),
        _ => return None,
    })
}

/// Wherever the identifiers are: in the address or in the body.
fn uris(query: &str, body: &Value) -> Vec<String> {
    let text = format!("{query} {body}").replace("%3A", ":").replace("%2C", ",");
    text.split("spotify:track:")
        .skip(1)
        .map(|rest| rest.chars().take_while(char::is_ascii_alphanumeric).collect())
        .collect()
}

fn first_track(body: &Value) -> String {
    let chosen = body["offset"]["uri"].as_str().or_else(|| body["uris"][0].as_str());
    chosen.and_then(|uri| uri.rsplit(':').next()).unwrap_or("first").to_owned()
}

fn page(items: Vec<Value>) -> Value {
    json!({ "total": items.len(), "items": items, "next": null, "limit": 50 })
}

fn device() -> Value {
    json!({
        "id": "kitchen", "name": "Kitchen", "type": "Speaker", "is_active": true,
        "is_restricted": false, "supports_volume": true, "volume_percent": 40,
    })
}

fn track(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Track {id}"), "type": "track",
        "uri": format!("spotify:track:{id}"), "duration_ms": 180_000,
        "artists": [{ "id": "ana", "name": "Ana" }],
        "album": { "id": "one", "name": "One", "images": [] },
        "is_playable": true, "explicit": false, "track_number": 1, "disc_number": 1,
    })
}
