//! Presentation logic without any toolkit.
//!
//! The UI sends [`Intent`]s to the [`Controller`] and draws the [`ViewUpdate`]s it gets back.
//! Everything in between
//! (navigation, formatting, loading states, optimistic feedback) lives here and is tested without
//! a window.

mod controller;
mod describe;
mod filter;
mod intent;
mod library;
mod message;
mod navigation;
mod page;
mod route;
mod screen;
mod search;
mod view;

pub use controller::{Controller, Host, UseCases};
pub use intent::{Intent, ItemAction, SettingChange};
pub use message::{Message, Post};
pub use route::{Route, Tab};
pub use view::{
    ArtistView, BusyState, Card, CardShape, CollectionHeader, CollectionKind, CollectionView,
    DeviceRow, DevicesView, HomeSection, HomeSectionKind, HomeView, LibraryFilter, LibraryItem,
    LibrarySort, LibraryView, LyricsView, MenuEntry, NoticeView, OnboardingStep, OnboardingView,
    Origin, PlayerView, QueueView, SearchFilter, SearchView, SettingsView, SheetView, ShellView,
    Subtitle, TrackRow, TrackState, View, ViewUpdate,
};
