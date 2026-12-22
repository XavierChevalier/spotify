use serde_json::json;
use sillon_application::ports::{PlaylistEditor, PortError, PortResult};
use sillon_domain::{MediaUri, Playlist, PlaylistId};

use crate::{
    catalog::playlist_content,
    client::{ApiClient, Request},
    parse,
};

/// The most the service accepts per request to `/playlists/{id}/items`.
const EDIT_BATCH: usize = 100;

impl PlaylistEditor for ApiClient {
    fn create(&self, name: &str, description: &str) -> PortResult<Playlist> {
        let mut body = json!({ "name": name, "public": false });
        if !description.is_empty() {
            body["description"] = description.into();
        }
        let (playlist, _) =
            self.read(&Request::post(["me", "playlists"]).json(body), parse::playlist)?;
        Ok(playlist)
    }

    fn update_details(&self, id: &PlaylistId, name: &str, description: &str) -> PortResult<()> {
        let body = json!({ "name": name, "description": description });
        self.send(&Request::put(["playlists", id.as_str()]).json(body))?;
        Ok(())
    }

    fn append(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()> {
        for batch in tracks.chunks(EDIT_BATCH) {
            let body = json!({ "uris": batch });
            self.send(&Request::post(["playlists", id.as_str(), "items"]).json(body))?;
        }
        Ok(())
    }

    fn remove(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()> {
        for batch in tracks.chunks(EDIT_BATCH) {
            let items: Vec<_> = batch.iter().map(|uri| json!({ "uri": uri })).collect();
            let request = Request::delete(["playlists", id.as_str(), "items"]);
            self.send(&request.json(json!({ "items": items })))?;
        }
        Ok(())
    }

    fn move_track(&self, id: &PlaylistId, from: usize, to: usize) -> PortResult<()> {
        if from == to {
            return Ok(());
        }
        let places = self.places(id, from.max(to))?;
        let (Some(&start), Some(&target)) = (places.get(from), places.get(to)) else {
            // The playlist was shortened elsewhere.
            return Err(PortError::NotFound);
        };
        let body = json!({
            "range_start": start,
            "range_length": 1,
            // Counted before the track leaves its place.
            "insert_before": if to > from { target + 1 } else { target },
        });
        let request = Request::put(["playlists", id.as_str(), "items"]).json(body);
        self.send(&request.not_repeatable())?;
        Ok(())
    }
}

impl ApiClient {
    /// Where the service places the tracks of a playlist, up to the one at index `last`.
    ///
    /// Positions differ from the indices of `PlaylistDetail::tracks`, which leaves out podcasts
    /// and local files. Reading them costs a request, but moving the wrong track is worse.
    fn places(&self, id: &PlaylistId, last: usize) -> PortResult<Vec<usize>> {
        let mut places = Vec::new();
        let mut position = 0;
        for page in self.pages(None, playlist_content(id), parse::entries) {
            for entry in page? {
                if entry.is_some() {
                    places.push(position);
                }
                position += 1;
            }
            if places.len() > last {
                break;
            }
        }
        Ok(places)
    }
}
