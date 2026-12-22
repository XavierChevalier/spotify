use std::time::Duration;

use serde_json::{Value, json};
use sillon_application::ports::{PlayRequest, PortError, PortResult, RemotePlayer, RemoteState};
use sillon_domain::{Device, DeviceId, MediaUri, PlayContext, RepeatMode, Track, TrackId};

use crate::{
    client::{ApiClient, Request},
    parse,
};

/// Longer lists are refused by the service for being too large.
const LONGEST_LIST: usize = 100;

impl ApiClient {
    fn command(&self, request: &Request) -> PortResult<()> {
        // The body of a success is sometimes a short text that is not JSON: nothing to read.
        self.send(request).map(drop)
    }
}

fn player(action: &str) -> [&str; 3] {
    ["me", "player", action]
}

impl RemotePlayer for ApiClient {
    fn state(&self) -> PortResult<Option<RemoteState>> {
        self.read(&Request::get(["me", "player"]).for_my_market(), parse::player_state)
    }

    fn devices(&self) -> PortResult<Vec<Device>> {
        self.read(&Request::get(player("devices")), parse::devices)
    }

    fn upcoming(&self) -> PortResult<Vec<Track>> {
        self.read(&Request::get(player("queue")), parse::queue)
    }

    fn transfer(&self, device: &DeviceId, play: bool) -> PortResult<()> {
        let body = json!({ "device_ids": [device], "play": play });
        self.command(&Request::put(["me", "player"]).json(body))
    }

    fn play(&self, request: &PlayRequest) -> PortResult<()> {
        self.command(&Request::put(player("play")).json(play_body(request)?))
    }

    fn resume(&self) -> PortResult<()> {
        self.command(&Request::put(player("play")))
    }

    fn pause(&self) -> PortResult<()> {
        self.command(&Request::put(player("pause")))
    }

    fn next(&self) -> PortResult<()> {
        self.command(&Request::post(player("next")))
    }

    fn previous(&self) -> PortResult<()> {
        self.command(&Request::post(player("previous")))
    }

    fn seek(&self, position: Duration) -> PortResult<()> {
        self.command(&Request::put(player("seek")).query("position_ms", position.as_millis()))
    }

    fn set_shuffle(&self, on: bool) -> PortResult<()> {
        self.command(&Request::put(player("shuffle")).query("state", on))
    }

    fn set_repeat(&self, mode: RepeatMode) -> PortResult<()> {
        let state = match mode {
            RepeatMode::Off => "off",
            RepeatMode::All => "context",
            RepeatMode::One => "track",
        };
        self.command(&Request::put(player("repeat")).query("state", state))
    }

    fn set_volume(&self, percent: u8) -> PortResult<()> {
        self.command(&Request::put(player("volume")).query("volume_percent", percent.min(100)))
    }

    fn enqueue(&self, track: &MediaUri) -> PortResult<()> {
        if !matches!(track, MediaUri::Track(_)) {
            return Err(PortError::Unsupported);
        }
        self.command(&Request::post(player("queue")).query("uri", track))
    }
}

fn play_body(request: &PlayRequest) -> PortResult<Value> {
    let start = request.start.as_ref();
    let mut body = json!({ "position_ms": request.position.as_millis() as u64 });
    // The service refuses to start an artist at a given track: that is a plain list then.
    let context = match &request.context {
        PlayContext::Artist(_) if start.is_some() => None,
        context => context.uri(),
    };
    if let Some(context) = context {
        body["context_uri"] = json!(context);
    } else {
        let tracks = window(&request.tracks, start);
        if tracks.is_empty() {
            return Err(PortError::Protocol("nothing to play".into()));
        }
        body["uris"] = tracks.iter().map(uri).collect();
    }
    if let Some(start) = start {
        // Also in a list that begins with it: shuffle would pick another first track.
        body["offset"] = json!({ "uri": uri(start) });
    }
    Ok(body)
}

fn uri(track: &TrackId) -> Value {
    json!(MediaUri::Track(track.clone()))
}

/// What is sent of a list: the start track and what follows it.
fn window<'a>(tracks: &'a [TrackId], start: Option<&'a TrackId>) -> &'a [TrackId] {
    let from = match start {
        Some(start) => match tracks.iter().position(|track| track == start) {
            Some(index) => index,
            None => return std::slice::from_ref(start),
        },
        None => 0,
    };
    &tracks[from..tracks.len().min(from + LONGEST_LIST)]
}
