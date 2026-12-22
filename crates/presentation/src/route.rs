use sillon_domain::{AlbumId, ArtistId, PlaylistId};

/// The three places of the app. Each keeps its own stack of pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Listen,
    Search,
    Library,
}

impl Tab {
    pub const ALL: [Self; 3] = [Self::Listen, Self::Search, Self::Library];
}

/// A page opened on top of a tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
    LikedTracks,
    Settings,
    Equalizer,
}
