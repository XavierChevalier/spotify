use std::time::Duration;

use sillon_application::{
    account::Language,
    playback::PlaybackMode,
    ports::{AudioQuality, MediaCommand},
};
use sillon_domain::{DeviceId, EntryId, EqPreset, MediaUri};

use crate::{LibraryFilter, LibrarySort, Route, SearchFilter, Tab};

/// Everything the user (or the system on their behalf) can ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    // --- Life cycle ---
    /// The app is visible: refresh what is stale.
    Resumed,
    /// The app is no longer visible: save, poll less.
    Paused,
    /// The time given by [`Controller::next_wakeup`](crate::Controller::next_wakeup) has come.
    Tick,
    /// The phone found or lost the network.
    Online(bool),
    Media(MediaCommand),

    // --- Navigation ---
    /// Selecting the current tab again goes back to its first page.
    SelectTab(Tab),
    Open(Route),
    /// System back: closes the topmost thing (sheet, player, page). When nothing is left to
    /// close, the shell view asks the platform to leave.
    Back,
    SetPlayerOpen(bool),
    SetQueueOpen(bool),
    SetLyricsOpen(bool),
    CloseSheet,
    DismissNotice,

    // --- Lists ---
    /// A track row of the visible page was tapped: play the page from there.
    PlayRow(usize),
    /// Plays a whole page or card. `shuffled: None` keeps the current mode.
    PlayAll {
        uri: Option<MediaUri>,
        shuffled: Option<bool>,
    },
    /// Opens the sheet of actions for a track, album, artist or playlist.
    ShowActions(MediaUri),
    /// An entry of the open sheet was chosen.
    Act(ItemAction),
    ToggleLike(MediaUri),
    /// Swipe on a row.
    Enqueue(MediaUri),
    /// The end of a paged list came into view.
    LoadMore,
    /// The user wants the current version of what is in front of them, or to try again.
    Refresh,

    // --- Player ---
    TogglePlay,
    Next,
    Previous,
    SeekTo(Duration),
    ToggleShuffle,
    CycleRepeat,
    SetVolume(u8),
    QueueJump(EntryId),
    QueueRemove(EntryId),
    /// Drop `entry` at this index of the upcoming list.
    QueueMove {
        entry: EntryId,
        to: usize,
    },
    QueueClear,
    /// `None` turns the timer off; `Some(ZERO)` stops at the end of the track.
    SetSleepTimer(Option<Duration>),
    ShowSleepTimer,
    ShowDevices,
    SelectDevice(DeviceId),
    /// Take the music back from another player.
    PlayHere,

    // --- Search ---
    QueryChanged(String),
    SubmitQuery,
    SetSearchFilter(SearchFilter),
    RecentSearchTapped(usize),
    RecentSearchRemoved(usize),
    ClearRecentSearches,

    // --- Library ---
    SetLibraryFilter(LibraryFilter),
    SetLibrarySort(LibrarySort),
    SetLibraryGrid(bool),
    FilterLibrary(String),
    ShowCreatePlaylist,
    CreatePlaylist {
        name: String,
        description: String,
    },
    RenamePlaylist {
        name: String,
        description: String,
    },
    /// Drag and drop inside an editable playlist.
    MovePlaylistTrack {
        from: usize,
        to: usize,
    },
    /// Search inside the open page.
    FilterPage(String),

    // --- Account and settings ---
    ClientIdChanged(String),
    OpenDeveloperDashboard,
    SignIn,
    CancelSignIn,
    EnableInAppPlayback,
    SignOut,
    Change(SettingChange),
}

/// Entries of the action sheet. Which ones are offered depends on the item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemAction {
    Play,
    PlayNext,
    AddToQueue,
    ToggleLike,
    /// Opens the list of editable playlists.
    AddToPlaylist,
    /// Chosen in that list.
    AddTo(MediaUri),
    NewPlaylistWithTrack,
    RemoveFromPlaylist,
    StartRadio,
    GoToAlbum,
    GoToArtist,
    EditPlaylist,
    DeletePlaylist,
    /// Second step of [`DeletePlaylist`](Self::DeletePlaylist).
    ConfirmDeletePlaylist,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingChange {
    Mode(PlaybackMode),
    Quality(AudioQuality),
    Crossfade(Duration),
    Normalize(bool),
    Mono(bool),
    Autoplay(bool),
    EqualizerBand { band: usize, gain_db: f32 },
    EqualizerPreset(EqPreset),
    Language(Language),
    CacheLimitMb(u32),
    ClearCache,
}
