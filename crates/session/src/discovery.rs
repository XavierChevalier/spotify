//! Lists of tracks and artists the public Web API does not serve.

use std::collections::{HashMap, HashSet};

use librespot_core::SpotifyId;
use librespot_protocol::{metadata, playlist4_external::SelectedListContent};
use protobuf::Message as _;
use serde::Deserialize;
use sillon_application::ports::{PortError, PortResult};
use sillon_domain::{Artist, ArtistId, MediaUri, PlaylistId, Track, TrackId};

use crate::{
    error::CallError,
    metadata::{artist, base62, fetch, fetch_one, fetch_tracks},
    service::Service,
};

/// What the service would play after `seed`, best first, without `seed` itself.
pub(crate) fn similar_tracks(
    service: &dyn Service,
    seed: &MediaUri,
    now_ms: u64,
) -> Result<Vec<Track>, CallError> {
    let mut seen = HashSet::from([seed.clone()]);
    let mut ids = parse_station(&service.station(seed)?)?;
    ids.retain(|id| seen.insert(MediaUri::Track(id.clone())));
    let mut tracks = fetch_tracks(service, ids, now_ms)?;
    tracks.retain(|track| track.playable);
    Ok(tracks)
}

/// The most played tracks of `id` where the listener lives.
pub(crate) fn popular_tracks(
    service: &dyn Service,
    id: &ArtistId,
    now_ms: u64,
) -> Result<Vec<Track>, CallError> {
    let message: metadata::Artist = fetch_one(service, &MediaUri::Artist(id.clone()))?;
    let country = service.listener().country;
    let chart = |code: &str| message.top_track.iter().find(|chart| chart.country() == code);
    // The chart without country is the worldwide one.
    let tracks = chart(&country).or_else(|| chart("")).map_or(&[][..], |chart| &chart.track);
    let ids = tracks.iter().filter_map(|track| base62(track.gid())).map(TrackId::new);
    fetch_tracks(service, ids, now_ms)
}

pub(crate) fn related_artists(
    service: &dyn Service,
    id: &ArtistId,
) -> Result<Vec<Artist>, CallError> {
    let message: metadata::Artist = fetch_one(service, &MediaUri::Artist(id.clone()))?;
    let is_complete = |message| artist(message).is_some_and(|artist| !artist.artwork.is_empty());
    let incomplete: Vec<_> = message
        .related
        .iter()
        .filter(|related| !is_complete(related))
        .filter_map(|related| base62(related.gid()))
        .map(|id| MediaUri::Artist(ArtistId::new(id)))
        .collect();
    let completed: HashMap<_, _> = fetch::<metadata::Artist>(service, &incomplete)?
        .into_iter()
        .map(|related| (related.gid().to_vec(), related))
        .collect();
    let related = message.related.iter();
    Ok(related.filter_map(|m| artist(completed.get(m.gid()).unwrap_or(m))).collect())
}

/// Every track of a playlist, whoever owns it. Podcasts and local files are left out.
pub(crate) fn playlist_tracks(
    service: &dyn Service,
    id: &PlaylistId,
    now_ms: u64,
) -> Result<Vec<Track>, CallError> {
    let id = SpotifyId::from_base62(id.as_str()).map_err(|_| PortError::NotFound)?;
    let ids = parse_playlist(&service.playlist(id)?)?;
    fetch_tracks(service, ids, now_ms)
}

fn parse_station(json: &[u8]) -> PortResult<Vec<TrackId>> {
    #[derive(Deserialize)]
    struct Station {
        tracks: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        #[serde(default)]
        original_gid: String,
    }
    let station: Station = serde_json::from_slice(json)
        .map_err(|_| PortError::Protocol("radio: unreadable station".into()))?;
    let gids = station.tracks.into_iter().map(|entry| entry.original_gid);
    // Despite its name the field is a base-62 id.
    Ok(gids.filter(|id| SpotifyId::from_base62(id).is_ok()).map(TrackId::new).collect())
}

fn parse_playlist(message: &[u8]) -> PortResult<Vec<TrackId>> {
    let playlist = SelectedListContent::parse_from_bytes(message)
        .map_err(|_| PortError::Protocol("playlist: unreadable content".into()))?;
    let contents = playlist.contents.get_or_default();
    if contents.truncated() {
        log::warn!("playlist cut after {} of {}", contents.items.len(), playlist.length());
    }
    let uris = contents.items.iter().filter_map(|item| item.uri().parse().ok());
    Ok(uris
        .filter_map(|uri| match uri {
            MediaUri::Track(id) => Some(id),
            _ => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use librespot_protocol::{
        metadata::{TopTracks, audio_file::Format},
        playlist4_external::{Item, ListItems},
    };
    use protobuf::MessageField;

    use super::*;
    use crate::testing::{FakeService, NOW_MS, artist_message, file, gid, id, playable_track};

    fn service_with_tracks(numbers: impl IntoIterator<Item = u8>) -> FakeService {
        let service = FakeService::default();
        for n in numbers {
            service.add_track(&playable_track(n, &[file(n, Format::OGG_VORBIS_160)]));
        }
        service
    }

    fn ids(tracks: &[Track]) -> Vec<TrackId> {
        tracks.iter().map(|track| track.id.clone()).collect()
    }

    fn station(ids: &[&str]) -> Vec<u8> {
        let tracks: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({"original_gid": id, "uri": format!("spotify:track:{id}")}))
            .collect();
        serde_json::json!({"uri": "spotify:station:test", "tracks": tracks, "next_page_url": ""})
            .to_string()
            .into_bytes()
    }

    fn playlist(uris: &[&str]) -> Vec<u8> {
        let items = uris.iter().map(|uri| {
            let mut item = Item::new();
            item.set_uri((*uri).into());
            item
        });
        let mut contents = ListItems { items: items.collect(), ..Default::default() };
        contents.set_pos(0);
        contents.set_truncated(false);
        SelectedListContent { contents: MessageField::some(contents), ..Default::default() }
            .write_to_bytes()
            .unwrap()
    }

    #[test]
    fn a_radio_keeps_the_order_and_drops_its_seed_repeats_and_unplayable_tracks() {
        let service = service_with_tracks([1, 2, 3]);
        service.add_track(&playable_track(4, &[]));
        let listed = [id(1), id(3), id(4), id(2), id(3)];
        *service.station.lock() = Ok(station(&listed.each_ref().map(TrackId::as_str)));

        let tracks = similar_tracks(&service, &MediaUri::Track(id(1)), NOW_MS).unwrap();
        assert_eq!(ids(&tracks), [id(3), id(2)]);
        let tracks = similar_tracks(&service, &MediaUri::Artist("a".into()), NOW_MS).unwrap();
        assert_eq!(ids(&tracks), [id(1), id(3), id(2)]);
    }

    #[test]
    fn what_is_not_an_id_is_never_asked_for() {
        let service = service_with_tracks([1]);
        *service.station.lock() = Ok(station(&["", id(1).as_str(), "spotify:track:1"]));
        let tracks = similar_tracks(&service, &MediaUri::Artist("a".into()), NOW_MS).unwrap();
        assert_eq!(ids(&tracks), [id(1)]);
        assert_eq!(*service.batch_sizes.lock(), [1], "it could fail the whole request");
    }

    #[test]
    fn an_unreadable_station_is_an_error() {
        let service = FakeService::default();
        *service.station.lock() = Ok(b"<html>".to_vec());
        let error = similar_tracks(&service, &MediaUri::Track(id(1)), NOW_MS).unwrap_err();
        assert!(matches!(error.error, PortError::Protocol(_)));
    }

    #[test]
    fn popular_tracks_follow_the_country_of_the_listener() {
        let service = service_with_tracks([1, 2, 3]);
        let chart = |country: &str, tracks: &[u8]| TopTracks {
            country: Some(country.into()),
            track: tracks
                .iter()
                .map(|n| metadata::Track { gid: Some(gid(*n)), ..Default::default() })
                .collect(),
            ..Default::default()
        };
        let mut message = artist_message(50, "Tin Orchard");
        message.top_track = vec![chart("", &[1]), chart("SE", &[2]), chart("FR", &[3, 1])];
        service.add_artist(&message);

        let popular = |country: &str| {
            service.listener.lock().country = country.into();
            let artist = ArtistId::new(id(50).as_str());
            ids(&popular_tracks(&service, &artist, NOW_MS).unwrap())
        };
        assert_eq!(popular("FR"), [id(3), id(1)]);
        assert_eq!(popular("JP"), [id(1)], "the worldwide chart");
    }

    #[test]
    fn related_artists_sent_as_bare_ids_are_completed() {
        let service = FakeService::default();
        let bare = |n| metadata::Artist { gid: Some(gid(n)), ..Default::default() };
        let mut message = artist_message(50, "Tin Orchard");
        message.related = vec![bare(51), artist_message(52, "Low Tide"), bare(53)];
        service.add_artist(&message);
        service.add_artist(&artist_message(51, "Paper Moths"));

        let related = related_artists(&service, &id(50).as_str().into()).unwrap();
        let names: Vec<_> = related.iter().map(|artist| artist.name.as_ref()).collect();
        assert_eq!(names, ["Paper Moths", "Low Tide"], "53 is unknown to the service");
        assert!(related.iter().all(|artist| !artist.artwork.is_empty()));
    }

    #[test]
    fn a_playlist_lists_its_tracks_only_repeats_included() {
        let service = service_with_tracks([1, 2]);
        let (one, two) = (format!("spotify:track:{}", id(1)), format!("spotify:track:{}", id(2)));
        *service.playlist.lock() =
            Ok(playlist(&[&two, "spotify:episode:1", "spotify:local:a:b:c:9", &one, &two]));
        let tracks = playlist_tracks(&service, &id(60).as_str().into(), NOW_MS).unwrap();
        assert_eq!(ids(&tracks), [id(2), id(1), id(2)]);
    }

    #[test]
    fn a_long_playlist_is_resolved_in_batches() {
        let service = service_with_tracks(1..=250);
        let uris: Vec<_> = (1..=250).map(|n| format!("spotify:track:{}", id(n))).collect();
        *service.playlist.lock() =
            Ok(playlist(&uris.iter().map(String::as_str).collect::<Vec<_>>()));
        let tracks = playlist_tracks(&service, &id(60).as_str().into(), NOW_MS).unwrap();
        assert_eq!(ids(&tracks), (1..=250).map(id).collect::<Vec<_>>());
        assert_eq!(service.batch_sizes.lock().iter().max(), Some(&100));
    }
}
