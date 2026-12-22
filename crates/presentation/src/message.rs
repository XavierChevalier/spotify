use std::sync::Arc;

use sillon_application::{
    AppEvent,
    library::{ArtistPage, HomePage, MediaItem, SearchView},
    ports::{AlbumDetail, PlaylistDetail, PortResult},
};
use sillon_domain::{Device, Lyrics, Track, TrackId};

use crate::Intent;

/// Something the [`Controller`](crate::Controller) has to react to.
///
/// Made from an [`Intent`] of the user, an [`AppEvent`] of the use cases, or by the controller
/// itself when something it asked for arrives.
#[derive(Debug)]
pub struct Message(pub(crate) Inner);

/// Sends a message to the controller, from any thread. It must not handle it on the spot.
pub type Post = Arc<dyn Fn(Message) + Send + Sync>;

#[derive(Debug)]
pub enum Inner {
    Intent(Intent),
    Event(AppEvent),
    Answer(Box<Answer>),
}

/// What the controller asked for.
#[derive(Debug)]
pub enum Answer {
    Home(PortResult<HomePage>),
    Search(SearchView),
    Page(Visit, PortResult<PageContent>),
    PlaylistEdited(PlaylistDetail),
    Lyrics(TrackId, PortResult<Option<Arc<Lyrics>>>),
    Devices(PortResult<Vec<Device>>),
    Synced(PortResult<()>),
    /// How what the user asked for again ended, after its content.
    Refreshed(Refresh, PortResult<()>),
    /// The tracks of an item that is not open.
    Tracks(Order, PortResult<Contents>),
}

/// Identifies a page opening: the answers to an earlier one are late.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visit(pub u64);

/// What the user can ask for again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    Home,
    Page(Visit),
    Library,
}

/// Identifies tracks asked for in order to do something with them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order(pub u64);

#[derive(Debug)]
pub enum PageContent {
    Album(AlbumDetail),
    Playlist(PlaylistDetail),
    Artist(ArtistPage),
}

#[derive(Debug)]
pub struct Contents {
    pub item: MediaItem,
    pub tracks: Vec<Track>,
}

impl From<Intent> for Message {
    fn from(intent: Intent) -> Self {
        Self(Inner::Intent(intent))
    }
}

impl From<AppEvent> for Message {
    fn from(event: AppEvent) -> Self {
        Self(Inner::Event(event))
    }
}

impl From<Answer> for Message {
    fn from(answer: Answer) -> Self {
        Self(Inner::Answer(Box::new(answer)))
    }
}
