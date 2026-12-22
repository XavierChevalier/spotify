//! Catalog metadata: what to ask, and how the answers become domain entities.

use std::{collections::HashMap, fmt::Write as _, sync::Arc, time::Duration};

use librespot_core::{SpotifyId, date::Date};
use librespot_protocol::{
    extended_metadata::{
        BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
    },
    extension_kind::ExtensionKind,
    metadata::{self, image::Size},
};
use protobuf::Message;
use sillon_application::ports::PortError;
use sillon_domain::{
    AlbumRef, Artist, ArtistId, ArtistRef, Artwork, ArtworkVariant, MediaUri, Track, TrackId,
};

use crate::{
    error::CallError,
    service::{Listener, Service},
};

/// Large enough to resolve a radio in one request, small enough to answer quickly.
const BATCH_LEN: usize = 100;

/// A kind of entity the service describes.
pub(crate) trait Entity: Message {
    const KIND: ExtensionKind;
}

impl Entity for metadata::Track {
    const KIND: ExtensionKind = ExtensionKind::TRACK_V4;
}

impl Entity for metadata::Artist {
    const KIND: ExtensionKind = ExtensionKind::ARTIST_V4;
}

/// Metadata of one entity.
pub(crate) fn fetch_one<M: Entity>(service: &dyn Service, uri: &MediaUri) -> Result<M, CallError> {
    fetch(service, std::slice::from_ref(uri))?.pop().ok_or_else(|| PortError::NotFound.into())
}

/// Metadata of `uris`, in order. Entities the service does not know are left out.
pub(crate) fn fetch<M: Entity>(
    service: &dyn Service,
    uris: &[MediaUri],
) -> Result<Vec<M>, CallError> {
    if uris.is_empty() {
        return Ok(Vec::new());
    }
    let answers = service.metadata(requests(M::KIND, uris))?;
    let found = index::<M>(answers);
    Ok(uris.iter().filter_map(|uri| found.get(&uri.to_string()).cloned()).collect())
}

/// Tracks of `ids`, in order. Those the service does not know are left out.
pub(crate) fn fetch_tracks(
    service: &dyn Service,
    ids: impl IntoIterator<Item = TrackId>,
    now_ms: u64,
) -> Result<Vec<Track>, CallError> {
    let uris: Vec<_> = ids.into_iter().map(MediaUri::Track).collect();
    let messages = fetch(service, &uris)?;
    let listener = service.listener();
    Ok(messages.iter().filter_map(|message| track(message, &listener, now_ms)).collect())
}

fn requests(kind: ExtensionKind, uris: &[MediaUri]) -> Vec<BatchedEntityRequest> {
    let mut unique: Vec<_> = uris.iter().map(ToString::to_string).collect();
    unique.sort_unstable();
    unique.dedup();
    unique
        .chunks(BATCH_LEN)
        .map(|batch| BatchedEntityRequest {
            entity_request: batch
                .iter()
                .map(|uri| EntityRequest {
                    entity_uri: uri.clone(),
                    query: vec![ExtensionQuery {
                        extension_kind: kind.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .collect()
}

/// Entities by URI.
fn index<M: Message>(answers: Vec<BatchedExtensionResponse>) -> HashMap<String, M> {
    let entries = answers
        .into_iter()
        .flat_map(|answer| answer.extended_metadata)
        .flat_map(|array| array.extension_data);
    entries
        .filter_map(|entry| {
            let message = M::parse_from_bytes(&entry.extension_data.as_ref()?.value).ok()?;
            Some((entry.entity_uri, message))
        })
        .collect()
}

/// Identifier as the rest of Sillon writes it. `None` when `gid` is not one.
pub(crate) fn base62(gid: &[u8]) -> Option<String> {
    SpotifyId::from_raw(gid).ok()?.to_base62().ok()
}

/// `None` when the message holds no usable track: tracks erased from the catalog have no name.
pub(crate) fn track(message: &metadata::Track, listener: &Listener, now_ms: u64) -> Option<Track> {
    if message.name().is_empty() {
        return None;
    }
    let album = message.album.get_or_default();
    Some(Track {
        id: TrackId::new(base62(message.gid())?),
        title: message.name().into(),
        artists: message.artist.iter().filter_map(artist_ref).collect(),
        album: AlbumRef {
            id: base62(album.gid())?.as_str().into(),
            title: album.name().into(),
            artwork: artwork(&album.cover_group.get_or_default().image, &album.cover),
        },
        duration: Duration::from_millis(message.duration().try_into().unwrap_or_default()),
        disc: message.disc_number().try_into().unwrap_or_default(),
        number: message.number().try_into().unwrap_or_default(),
        explicit: message.explicit(),
        playable: is_allowed_for(message, listener)
            && (is_streamable(message, listener, now_ms) || !message.alternative.is_empty()),
    })
}

fn artist_ref(message: &metadata::Artist) -> Option<ArtistRef> {
    Some(ArtistRef { id: ArtistId::new(base62(message.gid())?), name: message.name().into() })
}

pub(crate) fn artist(message: &metadata::Artist) -> Option<Artist> {
    if message.name().is_empty() {
        return None;
    }
    Some(Artist {
        id: ArtistId::new(base62(message.gid())?),
        name: message.name().into(),
        artwork: artwork(&message.portrait_group.get_or_default().image, &message.portrait),
    })
}

/// The service fills either `group` or the older `list`.
fn artwork(group: &[metadata::Image], list: &[metadata::Image]) -> Artwork {
    let images = if group.is_empty() { list } else { group };
    Artwork::new(
        images.iter().filter(|image| !image.file_id().is_empty()).map(|image| ArtworkVariant {
            url: image_url(image.file_id()),
            width: image_width(image),
        }),
    )
}

fn image_url(file_id: &[u8]) -> Arc<str> {
    let mut url = String::from("https://i.scdn.co/image/");
    for byte in file_id {
        // Writing to a `String` cannot fail.
        let _ = write!(url, "{byte:02x}");
    }
    url.into()
}

fn image_width(image: &metadata::Image) -> Option<u32> {
    match u32::try_from(image.width()) {
        Ok(width) if width > 0 => Some(width),
        _ => match image.size() {
            Size::SMALL => Some(64),
            Size::DEFAULT => Some(300),
            Size::LARGE => Some(640),
            Size::XLARGE => None,
        },
    }
}

/// Whether the settings of the account let `track` be played at all.
pub(crate) fn is_allowed_for(track: &metadata::Track, listener: &Listener) -> bool {
    listener.explicit_allowed || !track.explicit()
}

/// Whether `track` itself, not one of its alternatives, can be streamed now.
pub(crate) fn is_streamable(track: &metadata::Track, listener: &Listener, now_ms: u64) -> bool {
    !track.file.is_empty()
        && u64::try_from(track.earliest_live_timestamp()).unwrap_or_default() <= now_ms
        && is_released(&track.availability, now_ms)
        && is_offered_in_country(&track.restriction, listener)
}

fn is_released(availabilities: &[metadata::Availability], now_ms: u64) -> bool {
    availabilities.is_empty()
        || availabilities.iter().any(|availability| {
            Date::try_from(availability.start.get_or_default())
                .is_ok_and(|start| u64::try_from(start.as_timestamp_ms()).unwrap_or(0) <= now_ms)
        })
}

/// The first restriction on the listener's catalogue decides.
fn is_offered_in_country(restrictions: &[metadata::Restriction], listener: &Listener) -> bool {
    if listener.country.is_empty() {
        // Not told yet: let the service decide when the audio is requested.
        return true;
    }
    // Two-letter codes, without separator.
    let lists = |codes: &str| {
        codes.as_bytes().chunks_exact(2).any(|code| code == listener.country.as_bytes())
    };
    restrictions
        .iter()
        .filter(|restriction| restriction.catalogue_str.contains(&listener.catalogue))
        .find_map(|restriction| {
            if restriction.has_countries_allowed() {
                Some(lists(restriction.countries_allowed()))
            } else if restriction.has_countries_forbidden() {
                Some(!lists(restriction.countries_forbidden()))
            } else {
                None
            }
        })
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use librespot_protocol::metadata::{Availability, Restriction, audio_file::Format};
    use protobuf::MessageField;

    use super::*;
    use crate::testing::{FakeService, NOW_MS, artist_message, file, gid, id, playable_track};

    const DAY_MS: u64 = 86_400_000;

    fn listener(country: &str) -> Listener {
        Listener { country: country.into(), catalogue: "premium".into(), explicit_allowed: true }
    }

    fn streamable_track() -> metadata::Track {
        playable_track(1, &[file(9, Format::OGG_VORBIS_160)])
    }

    fn is_playable(message: &metadata::Track, listener: &Listener) -> bool {
        track(message, listener, NOW_MS).unwrap().playable
    }

    #[test]
    fn a_track_keeps_everything_the_screens_show() {
        let mut message = streamable_track();
        message.set_number(7);
        message.set_disc_number(2);
        message.set_duration(123_456);
        message.set_explicit(true);
        let track = track(&message, &listener("FR"), NOW_MS).unwrap();
        assert_eq!(track.id, id(1));
        assert_eq!(track.title.as_ref(), "Tide 1");
        assert_eq!(track.artist_line(), "Low Tide");
        assert_eq!(track.album.title.as_ref(), "Harbour Songs");
        assert_eq!(track.album.id.as_str(), id(1).as_str());
        assert_eq!(track.duration, Duration::from_millis(123_456));
        assert_eq!((track.disc, track.number), (2, 7));
        assert!(track.explicit && track.playable);
    }

    #[test]
    fn a_track_that_left_the_catalog_is_skipped() {
        let mut nameless = streamable_track();
        nameless.set_name(String::new());
        let mut without_id = streamable_track();
        without_id.clear_gid();
        for message in [nameless, without_id, metadata::Track::new()] {
            assert_eq!(track(&message, &listener("FR"), NOW_MS), None);
        }
    }

    #[test]
    fn numbers_out_of_range_do_not_wrap() {
        let mut message = streamable_track();
        message.set_number(-3);
        message.set_disc_number(70_000);
        message.set_duration(-1);
        let track = track(&message, &listener("FR"), NOW_MS).unwrap();
        assert_eq!((track.disc, track.number, track.duration), (0, 0, Duration::ZERO));
    }

    #[test]
    fn artwork_links_to_every_size_with_its_width() {
        let track = track(&streamable_track(), &listener("FR"), NOW_MS).unwrap();
        let url = format!("https://i.scdn.co/image/{}", "01".repeat(20));
        for pixels in [64, 300, 640] {
            assert_eq!(track.album.artwork.url_for(pixels).unwrap().as_ref(), url);
        }

        let image = |id: u8, size, width| metadata::Image {
            file_id: Some(vec![id]),
            size: Some(protobuf::EnumOrUnknown::new(size)),
            width,
            ..Default::default()
        };
        let images = [
            image(0x40, Size::SMALL, None),
            image(0x0a, Size::DEFAULT, None),
            image(0xff, Size::LARGE, Some(700)),
            metadata::Image::new(),
        ];
        let artwork = artwork(&[], &images);
        let url_for = |pixels| artwork.url_for(pixels).unwrap().rsplit('/').next().unwrap();
        assert_eq!(url_for(64), "40");
        assert_eq!(url_for(300), "0a");
        assert_eq!(url_for(700), "ff", "a width given by the service wins over the size class");
        assert_eq!(url_for(1), "40", "a picture without id is left out");
    }

    #[test]
    fn an_artist_uses_the_portrait_group_first() {
        let mut message = artist_message(1, "Low Tide");
        assert!(artist(&message).unwrap().artwork.url_for(300).unwrap().ends_with("0101"));
        message.portrait_group =
            MessageField::some(metadata::ImageGroup { image: vec![], ..Default::default() });
        message.portrait_group.mut_or_insert_default().image =
            artist_message(2, "").portrait.clone();
        assert!(artist(&message).unwrap().artwork.url_for(300).unwrap().ends_with("0202"));
        assert_eq!(artist(&artist_message(1, "")), None);
    }

    #[test]
    fn countries_decide_whether_a_track_is_playable() {
        let allowed = |codes: &str| {
            let mut restriction = Restriction::new();
            restriction.set_countries_allowed(codes.into());
            restriction
        };
        let forbidden = |codes: &str| {
            let mut restriction = Restriction::new();
            restriction.set_countries_forbidden(codes.into());
            restriction
        };
        for (restriction, catalogue, country, expected) in [
            (allowed("SEFR"), "premium", "FR", true),
            (allowed("SEFR"), "premium", "US", false),
            // Codes are read two by two: "EF" is not a country of the list.
            (allowed("SEFR"), "premium", "EF", false),
            (allowed(""), "premium", "FR", false),
            (forbidden("SEFR"), "premium", "FR", false),
            (forbidden("SEFR"), "premium", "US", true),
            (allowed("SE"), "free", "FR", true),
            (allowed("SE"), "premium", "", true),
            (Restriction::new(), "premium", "FR", true),
        ] {
            let mut message = streamable_track();
            let case = format!("{restriction:?} for {catalogue} in {country:?}");
            message.restriction = vec![restriction];
            message.restriction[0].catalogue_str = vec![catalogue.into()];
            assert_eq!(is_playable(&message, &listener(country)), expected, "{case}");
        }
    }

    #[test]
    fn a_track_is_not_playable_before_its_release() {
        let date = |year| {
            let mut date = metadata::Date::new();
            date.set_year(year);
            date
        };
        let available_from = |years: &[i32]| {
            let mut message = streamable_track();
            message.availability = years
                .iter()
                .map(|year| Availability {
                    start: MessageField::some(date(*year)),
                    ..Default::default()
                })
                .collect();
            is_playable(&message, &listener("FR"))
        };
        // Tests happen on the first day of 2026.
        assert!(available_from(&[2026]));
        assert!(!available_from(&[2027]));
        assert!(available_from(&[2027, 2020]));

        let mut message = streamable_track();
        message.set_earliest_live_timestamp((NOW_MS + DAY_MS).cast_signed());
        assert!(!is_playable(&message, &listener("FR")));
        message.set_earliest_live_timestamp(NOW_MS.cast_signed());
        assert!(is_playable(&message, &listener("FR")));
    }

    #[test]
    fn a_track_without_files_is_only_playable_through_an_alternative() {
        let mut message = playable_track(1, &[]);
        assert!(!is_playable(&message, &listener("FR")));
        message.alternative = vec![metadata::Track { gid: Some(gid(2)), ..Default::default() }];
        assert!(is_playable(&message, &listener("FR")));
    }

    #[test]
    fn the_explicit_filter_of_the_account_is_respected() {
        let mut message = streamable_track();
        let filtering = Listener { explicit_allowed: false, ..listener("FR") };
        assert!(is_playable(&message, &filtering));
        message.set_explicit(true);
        assert!(!is_playable(&message, &filtering));
    }

    #[test]
    fn requests_name_each_entity_once_with_its_kind() {
        let uris: Vec<_> = [1, 2, 1].map(|n| MediaUri::Track(id(n))).to_vec();
        let requests = requests(ExtensionKind::TRACK_V4, &uris);
        assert_eq!(requests.len(), 1);
        let entities = &requests[0].entity_request;
        assert_eq!(entities.len(), 2);
        for entity in entities {
            assert!(entity.entity_uri.starts_with("spotify:track:"));
            assert_eq!(entity.query[0].extension_kind.enum_value(), Ok(ExtensionKind::TRACK_V4));
        }
    }

    #[test]
    fn nothing_is_asked_for_an_empty_list() {
        let service = FakeService::default();
        assert_eq!(fetch_tracks(&service, [], NOW_MS), Ok(vec![]));
        assert!(service.batch_sizes.lock().is_empty());
    }
}
