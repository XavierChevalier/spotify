//! View models: plain data, ready to draw. Text that needs translating travels as structured
//! values ([`Subtitle`], counts, enums); the UI owns the wording.

use std::{sync::Arc, time::Duration};

use sillon_application::{
    Capabilities, PlaybackStatus,
    account::Language,
    playback::PlaybackMode,
    ports::{AudioQuality, PortError},
};
use sillon_domain::{
    AlbumKind, DeviceId, DeviceKind, EntryId, EqPreset, EqualizerCurve, MediaUri, RepeatMode,
};

use crate::{ItemAction, Route, Tab};

/// Where updates go. Called from the core thread; the UI forwards them to its own.
pub trait View: Send + Sync {
    fn update(&self, update: ViewUpdate);
}

/// One region of the screen, complete. Only regions that changed are sent.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewUpdate {
    Shell(ShellView),
    Onboarding(OnboardingView),
    Home(HomeView),
    Search(SearchView),
    Library(LibraryView),
    Collection(CollectionView),
    Artist(ArtistView),
    Player(PlayerView),
    Queue(QueueView),
    Lyrics(LyricsView),
    Devices(DevicesView),
    Sheet(Option<SheetView>),
    Settings(SettingsView),
    Notice(Option<NoticeView>),
    /// Nothing is left to close: put the app in the background.
    LeaveApp,
}

#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts of one screen, not a state")]
pub struct ShellView {
    pub signed_in: bool,
    pub tab: Tab,
    /// Page on top of the tab, `None` for its first page.
    pub page: Option<Route>,
    /// Pages open on this tab: tells a push from a pop.
    pub depth: usize,
    pub player_open: bool,
    pub queue_open: bool,
    pub lyrics_open: bool,
    pub offline: bool,
    /// The user asked again for what is on screen, which stays there meanwhile.
    pub refreshing: bool,
}

/// State of a region that loads its content.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BusyState {
    #[default]
    Ready,
    /// Nothing to show yet.
    Loading,
    /// Nothing to show, and why. Offers to retry.
    Failed(PortError),
}

// --- Building blocks -----------------------------------------------------------------------

/// Second line of a card or a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Subtitle {
    #[default]
    None,
    /// Names, already joined.
    Text(Arc<str>),
    /// "Album · Ana" (or single, compilation).
    Album { kind: AlbumKind, artists: Arc<str>, year: Option<u16> },
    /// "Playlist · Ana"
    Playlist { owner: Arc<str> },
    /// "Artist"
    Artist,
    /// "12 tracks"
    TrackCount(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackState {
    #[default]
    Idle,
    /// This is the current track.
    Current,
    Unplayable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackRow {
    pub uri: MediaUri,
    pub title: Arc<str>,
    pub artists: Arc<str>,
    /// Small rendition. `None` on album pages, where rows show `number` instead.
    pub artwork: Option<Arc<str>>,
    pub number: u16,
    /// "3:05"
    pub duration: Arc<str>,
    pub explicit: bool,
    pub liked: bool,
    pub state: TrackState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardShape {
    #[default]
    Square,
    Round,
}

/// Something that opens a page: album, artist, playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub uri: MediaUri,
    pub title: Arc<str>,
    pub subtitle: Subtitle,
    pub artwork: Option<Arc<str>>,
    pub shape: CardShape,
}

// --- First pages ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeSectionKind {
    /// Compact tiles to pick up where the user left off.
    Resume,
    RecentlyPlayed,
    OnRepeat,
    YourArtists,
    Rediscover,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeSection {
    pub kind: HomeSectionKind,
    /// Cards, or tracks shown as cards whose tap plays the section from there.
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HomeView {
    pub busy: BusyState,
    /// Local hour, 0..=23: morning, afternoon or evening greeting.
    pub hour: u8,
    pub user_name: Arc<str>,
    pub sections: Vec<HomeSection>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchFilter {
    #[default]
    All,
    Tracks,
    Artists,
    Albums,
    Playlists,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchView {
    pub busy: BusyState,
    pub query: Arc<str>,
    pub filter: SearchFilter,
    /// Shown while the query is empty.
    pub recent: Vec<Arc<str>>,
    pub best: Option<Card>,
    pub tracks: Vec<TrackRow>,
    /// Albums, artists and playlists according to the filter.
    pub cards: Vec<Card>,
    /// The query is not empty and nothing matches.
    pub no_match: bool,
    pub has_more: bool,
    /// The last page asked for did not come: only the user asks again.
    pub has_failed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryFilter {
    #[default]
    All,
    Playlists,
    Albums,
    Artists,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibrarySort {
    #[default]
    Recent,
    Name,
    /// Owner or artist.
    Creator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryItem {
    /// Always first when shown.
    LikedTracks {
        count: u32,
    },
    Card(Card),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryView {
    pub busy: BusyState,
    pub syncing: bool,
    pub filter: LibraryFilter,
    pub sort: LibrarySort,
    pub grid: bool,
    pub query: Arc<str>,
    pub items: Vec<LibraryItem>,
}

// --- Pages ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollectionKind {
    #[default]
    Album,
    Playlist,
    LikedTracks,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionHeader {
    pub kind: CollectionKind,
    pub uri: Option<MediaUri>,
    pub title: Arc<str>,
    pub subtitle: Subtitle,
    pub description: Arc<str>,
    /// Large rendition.
    pub artwork: Option<Arc<str>>,
    pub track_count: u32,
    pub total: Duration,
    /// In the user's library.
    pub saved: bool,
    pub editable: bool,
}

/// Album, playlist and liked tracks share one page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectionView {
    pub busy: BusyState,
    pub header: CollectionHeader,
    /// Shared, so that a large list costs nothing to pass around.
    pub tracks: Arc<[TrackRow]>,
    /// The service hides the content, but the whole can be played remotely.
    pub hidden_content: bool,
    pub filter: Arc<str>,
    /// This page is what plays now.
    pub playing: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistView {
    pub busy: BusyState,
    pub uri: Option<MediaUri>,
    pub name: Arc<str>,
    pub artwork: Option<Arc<str>>,
    pub followed: bool,
    pub popular: Vec<TrackRow>,
    pub albums: Vec<Card>,
    pub singles: Vec<Card>,
    pub related: Vec<Card>,
    pub playing: bool,
}

// --- Playback ------------------------------------------------------------------------------

/// What the music is played from: "Playing from …".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    #[default]
    None,
    /// An album, a playlist or an artist.
    Named(Arc<str>),
    LikedTracks,
    Radio,
}

#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts of one screen, not a state")]
pub struct PlayerView {
    /// `false` hides the mini player.
    pub visible: bool,
    pub status: PlaybackStatus,
    pub uri: Option<MediaUri>,
    pub title: Arc<str>,
    pub artists: Arc<str>,
    pub artwork: Option<Arc<str>>,
    /// Loaded in advance, so that the next track shows at once.
    pub next_artwork: Option<Arc<str>>,
    pub origin: Origin,
    pub position: Duration,
    pub duration: Duration,
    pub liked: bool,
    pub shuffled: bool,
    pub repeat: RepeatMode,
    pub volume: Option<u8>,
    /// Name of the remote player; `None` when Sillon plays by itself.
    pub device: Option<Arc<str>>,
    pub has_lyrics: bool,
    pub sleep_minutes: Option<u32>,
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueView {
    pub current: Option<TrackRow>,
    pub manual: Vec<(EntryId, TrackRow)>,
    pub following: Vec<(EntryId, TrackRow)>,
    pub origin: Origin,
    pub editable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricsView {
    pub busy: BusyState,
    pub lines: Arc<[Arc<str>]>,
    /// Start of each line, for "tap to seek". Empty when the lyrics are not synchronized.
    pub starts: Arc<[Duration]>,
    pub active: Option<usize>,
    pub provider: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: DeviceId,
    pub name: Arc<str>,
    pub kind: DeviceKind,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DevicesView {
    pub busy: BusyState,
    /// Whether Sillon itself is the player. `None` when it cannot be.
    pub here: Option<bool>,
    pub devices: Vec<DeviceRow>,
}

// --- Overlays ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    pub action: ItemAction,
    /// For toggles (like, follow): the current state.
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SheetView {
    Actions {
        item: Card,
        entries: Vec<MenuEntry>,
    },
    /// "Add to playlist"
    PlaylistPicker {
        playlists: Vec<Card>,
    },
    PlaylistEditor {
        name: Arc<str>,
        description: Arc<str>,
        creating: bool,
    },
    ConfirmDelete {
        name: Arc<str>,
    },
    SleepTimer {
        active_minutes: Option<u32>,
    },
    /// The rows come from [`DevicesView`].
    Devices,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeView {
    /// Grows with each notice, so that the same text shown twice animates twice.
    pub id: u64,
    pub notice: sillon_application::Notice,
}

// --- Account and settings ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnboardingStep {
    /// What is needed and why, and the client id field.
    #[default]
    ClientId,
    /// Waiting for the browser.
    Authorizing,
    /// Signed in: choose between in-app and remote playback.
    Playback,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnboardingView {
    pub step: OnboardingStep,
    /// The user is back from the browser, but nothing else is: offer to open its page again.
    pub unanswered: bool,
    pub client_id: Arc<str>,
    pub client_id_valid: bool,
    pub error: Option<PortError>,
}

#[derive(Clone, Debug, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts of one screen, not a state")]
pub struct SettingsView {
    pub user_name: Arc<str>,
    pub avatar: Option<Arc<str>>,
    pub mode: PlaybackMode,
    pub in_app_enabled: bool,
    /// The service refused in-app playback to this account.
    pub in_app_refused: bool,
    pub quality: AudioQuality,
    pub crossfade: Duration,
    pub normalize: bool,
    pub mono: bool,
    pub autoplay: bool,
    pub equalizer: EqualizerCurve,
    pub preset: Option<EqPreset>,
    pub language: Language,
    pub cache_limit_mb: u32,
    pub version: &'static str,
}
