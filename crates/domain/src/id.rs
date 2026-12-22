//! Identifiers. Cheap to clone (`Arc<str>`) and impossible to mix up between kinds.

use std::{fmt, str::FromStr, sync::Arc};

use serde::{Deserialize, Serialize};

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Arc<str>);

        impl $name {
            pub fn new(id: impl Into<Arc<str>>) -> Self {
                Self(id.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self::new(id)
            }
        }
    };
}

id_type!(/** Base-62 track identifier. */ TrackId);
id_type!(/** Base-62 album identifier. */ AlbumId);
id_type!(/** Base-62 artist identifier. */ ArtistId);
id_type!(/** Base-62 playlist identifier. */ PlaylistId);
id_type!(/** Account identifier. */ UserId);
id_type!(/** Playback device identifier. */ DeviceId);

/// A `spotify:<kind>:<id>` resource name, restricted to the kinds Sillon supports.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum MediaUri {
    Track(TrackId),
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
}

/// The text is not a URI Sillon can use (malformed, or an unsupported kind such as a podcast).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UriParseError(pub String);

impl fmt::Display for UriParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unsupported media URI: {}", self.0)
    }
}

impl std::error::Error for UriParseError {}

impl MediaUri {
    /// The bare identifier, without the `spotify:<kind>:` prefix.
    pub fn id(&self) -> &str {
        match self {
            Self::Track(id) => id.as_str(),
            Self::Album(id) => id.as_str(),
            Self::Artist(id) => id.as_str(),
            Self::Playlist(id) => id.as_str(),
        }
    }

    const fn kind(&self) -> &'static str {
        match self {
            Self::Track(_) => "track",
            Self::Album(_) => "album",
            Self::Artist(_) => "artist",
            Self::Playlist(_) => "playlist",
        }
    }
}

impl fmt::Display for MediaUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "spotify:{}:{}", self.kind(), self.id())
    }
}

impl From<MediaUri> for String {
    fn from(uri: MediaUri) -> Self {
        uri.to_string()
    }
}

impl TryFrom<String> for MediaUri {
    type Error = UriParseError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl FromStr for MediaUri {
    type Err = UriParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let unsupported = || UriParseError(text.to_owned());
        let rest = text.strip_prefix("spotify:").ok_or_else(unsupported)?;
        let (kind, id) = rest.split_once(':').ok_or_else(unsupported)?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(unsupported());
        }
        match kind {
            "track" => Ok(Self::Track(id.into())),
            "album" => Ok(Self::Album(id.into())),
            "artist" => Ok(Self::Artist(id.into())),
            "playlist" => Ok(Self::Playlist(id.into())),
            _ => Err(unsupported()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_round_trips_through_text() {
        for text in [
            "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            "spotify:album:a1",
            "spotify:artist:b2",
            "spotify:playlist:c3",
        ] {
            assert_eq!(text.parse::<MediaUri>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn uri_rejects_unsupported_kinds_and_malformed_text() {
        for text in [
            "spotify:episode:abc",
            "spotify:show:abc",
            "spotify:track:",
            "spotify:track:../../me",
            "spotify:track:a?b=c",
            "track:abc",
            "",
        ] {
            assert_eq!(text.parse::<MediaUri>(), Err(UriParseError(text.to_owned())), "{text:?}");
        }
    }

    #[test]
    fn uri_serializes_as_plain_text() {
        let json = serde_json::to_string(&MediaUri::Track("abc".into())).unwrap();
        assert_eq!(json, "\"spotify:track:abc\"");
        assert!(serde_json::from_str::<MediaUri>("\"spotify:show:abc\"").is_err());
    }
}
