//! Invented answers of the service. `track("a")` is the JSON form of `sample::track("a")`, and so
//! on, surrounded by fields Sillon does not read.

use serde_json::{Value, json};

fn images(id: &str) -> Value {
    json!([640, 300, 64].map(|width| {
        json!({ "url": format!("https://img.test/{id}/{width}"), "width": width, "height": width })
    }))
}

fn artist_ref(id: &str, name: &str) -> Value {
    json!({
        "id": id, "name": name, "type": "artist", "uri": format!("spotify:artist:{id}"),
        "href": format!("https://api.test/artists/{id}"), "external_urls": {},
    })
}

pub fn track(id: &str) -> Value {
    json!({
        "id": id,
        "name": format!("Track {id}"),
        "type": "track",
        "uri": format!("spotify:track:{id}"),
        "artists": [artist_ref(&format!("artist-{id}"), &format!("Artist {id}"))],
        "album": {
            "id": format!("album-{id}"),
            "name": format!("Album {id}"),
            "type": "album",
            "images": images(id),
            "artists": [],
        },
        "duration_ms": 180_000,
        "disc_number": 1,
        "track_number": 1,
        "explicit": false,
        "is_local": false,
        "is_playable": true,
        "preview_url": null,
        "external_urls": {},
    })
}

/// What `/albums/{id}/tracks` lists: a track that does not say which album it is on.
pub fn album_track(id: &str, disc: u16, number: u16) -> Value {
    let mut track = track(id);
    track["disc_number"] = disc.into();
    track["track_number"] = number.into();
    if let Some(fields) = track.as_object_mut() {
        fields.remove("album");
    }
    track
}

pub fn album(id: &str) -> Value {
    json!({
        "id": id,
        "name": format!("Album {id}"),
        "type": "album",
        "album_type": "album",
        "artists": [artist_ref("ana", "Ana")],
        "images": images(id),
        "release_date": "2020-05-01",
        "release_date_precision": "day",
        "total_tracks": 10,
        "external_urls": {},
    })
}

pub fn artist(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Artist {id}"), "type": "artist", "images": images(id),
        "genres": [], "external_urls": {},
    })
}

/// A playlist without its content.
pub fn playlist(id: &str) -> Value {
    json!({
        "id": id,
        "name": format!("Playlist {id}"),
        "description": null,
        "type": "playlist",
        "owner": { "id": "me", "display_name": "Me", "type": "user" },
        "images": images(id),
        "collaborative": false,
        "public": true,
        "snapshot_id": "1",
    })
}

pub fn episode(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Episode {id}"), "type": "episode",
        "uri": format!("spotify:episode:{id}"), "duration_ms": 1_800_000, "show": {},
    })
}

/// A file of the user's own computer: it has no identifier.
pub fn local_file(name: &str) -> Value {
    json!({ "id": null, "name": name, "type": "track", "is_local": true, "artists": [] })
}

/// An entry of a playlist, as named since 2026.
pub fn entry(item: &Value) -> Value {
    json!({ "added_at": "2026-01-01T00:00:00Z", "is_local": false, "item": item })
}

/// The last page of a listing.
pub fn last_page(items: &[Value], total: usize) -> Value {
    json!({ "items": items, "next": null, "total": total, "limit": 50, "href": "https://api.test" })
}

/// A page followed by others.
pub fn page(items: &[Value], total: usize) -> Value {
    let mut page = last_page(items, total);
    page["next"] = "https://api.test/next".into();
    page
}
