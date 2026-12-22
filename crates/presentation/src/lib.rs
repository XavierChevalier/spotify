//! Presentation logic without any toolkit.
//!
//! The UI sends [`Intent`]s and draws the [`ViewUpdate`]s it gets back. Everything in between
//! (navigation, formatting, loading states, optimistic feedback) lives here and is tested without
//! a window.

mod intent;
mod route;
mod view;

pub use intent::{Intent, ItemAction, SettingChange};
pub use route::{Route, Tab};
pub use view::{
    ArtistView, BusyState, Card, CardShape, CollectionHeader, CollectionKind, CollectionView,
    DeviceRow, DevicesView, HomeSection, HomeSectionKind, HomeView, LibraryFilter, LibraryItem,
    LibrarySort, LibraryView, LyricsView, MenuEntry, NoticeView, OnboardingStep, OnboardingView,
    PlayerView, QueueView, SearchFilter, SearchView, SettingsView, SheetView, ShellView, Subtitle,
    TrackRow, TrackState, View, ViewUpdate,
};
