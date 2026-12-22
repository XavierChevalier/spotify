//! From view models to the plain structures drawn by Slint. One function per type, no decision.

use std::{rc::Rc, sync::Arc, time::Duration};

use sillon_application::{Notice, PlaybackStatus, account::Language, playback, ports};
use sillon_domain::{self as domain, AlbumKind, RepeatMode};
use sillon_presentation as view;
use slint::{ModelRc, SharedString, VecModel};

use crate::generated as ui;

pub fn text(value: &str) -> SharedString {
    value.into()
}

pub fn art(url: Option<&Arc<str>>) -> SharedString {
    url.map(|url| text(url)).unwrap_or_default()
}

pub fn int(value: impl TryInto<i32>) -> i32 {
    value.try_into().unwrap_or(i32::MAX)
}

pub fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(items.into_iter().collect::<VecModel<T>>()))
}

/// "3:05", or "1:02:09" from one hour on.
pub fn clock(duration: Duration) -> SharedString {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        slint::format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        slint::format!("{minutes}:{seconds:02}")
    }
}

/// "42 min", or "1 h 05" from one hour on. Reads the same in French and English.
pub fn total(duration: Duration) -> SharedString {
    let minutes = (duration.as_secs() + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => SharedString::default(),
        (0, minutes) => slint::format!("{minutes} min"),
        (hours, minutes) => slint::format!("{hours} h {minutes:02}"),
    }
}

pub fn fraction(position: Duration, duration: Duration) -> f32 {
    if duration.is_zero() {
        0.0
    } else {
        (position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
    }
}

pub fn problem(error: &ports::PortError) -> ui::Problem {
    use ports::PortError as E;
    match error {
        E::Offline => ui::Problem::Offline,
        E::Unauthorized => ui::Problem::Unauthorized,
        E::PremiumRequired => ui::Problem::PremiumRequired,
        E::RateLimited { .. } => ui::Problem::RateLimited,
        E::NotFound => ui::Problem::NotFound,
        E::Forbidden => ui::Problem::Forbidden,
        E::Unsupported => ui::Problem::Unsupported,
        E::NoActiveDevice => ui::Problem::NoDevice,
        E::NativePlaybackRefused => ui::Problem::Refused,
        E::Storage(_) | E::Protocol(_) => ui::Problem::Unknown,
    }
}

pub fn busy(state: &view::BusyState) -> ui::Busy {
    match state {
        view::BusyState::Ready => ui::Busy { loading: false, problem: ui::Problem::None },
        view::BusyState::Loading => ui::Busy { loading: true, problem: ui::Problem::None },
        view::BusyState::Failed(error) => ui::Busy { loading: false, problem: problem(error) },
    }
}

pub fn subtitle(value: &view::Subtitle) -> ui::Subtitle {
    use ui::SubtitleKind as Kind;
    let plain = |kind, name: &str| ui::Subtitle { kind, text: text(name), year: 0, count: 0 };
    match value {
        view::Subtitle::None => plain(Kind::None, ""),
        view::Subtitle::Text(value) => plain(Kind::Text, value),
        view::Subtitle::Album { kind, artists, year } => ui::Subtitle {
            year: year.map_or(0, i32::from),
            ..plain(
                match kind {
                    AlbumKind::Album => Kind::Album,
                    AlbumKind::Single => Kind::Single,
                    AlbumKind::Compilation => Kind::Compilation,
                },
                artists,
            )
        },
        view::Subtitle::Playlist { owner } => plain(Kind::Playlist, owner),
        view::Subtitle::Artist => plain(Kind::Artist, ""),
        view::Subtitle::TrackCount(count) => {
            ui::Subtitle { count: int(*count), ..plain(Kind::TrackCount, "") }
        }
    }
}

pub fn card(value: &view::Card) -> ui::Card {
    ui::Card {
        uri: slint::format!("{}", value.uri),
        title: text(&value.title),
        subtitle: subtitle(&value.subtitle),
        art: art(value.artwork.as_ref()),
        round: value.shape == view::CardShape::Round,
    }
}

pub fn cards(values: &[view::Card]) -> ModelRc<ui::Card> {
    model(values.iter().map(card))
}

pub fn track(value: &view::TrackRow) -> ui::TrackRow {
    ui::TrackRow {
        uri: slint::format!("{}", value.uri),
        title: text(&value.title),
        artists: text(&value.artists),
        art: art(value.artwork.as_ref()),
        number: value.number.into(),
        duration: text(&value.duration),
        explicit: value.explicit,
        liked: value.liked,
        state: match value.state {
            view::TrackState::Idle => ui::RowState::Idle,
            view::TrackState::Current => ui::RowState::Current,
            view::TrackState::Unplayable => ui::RowState::Unplayable,
        },
    }
}

pub fn queue_row((entry, row): &(domain::EntryId, view::TrackRow)) -> ui::QueueRow {
    ui::QueueRow { entry: slint::format!("{}", entry.0), track: track(row) }
}

pub fn device(value: &view::DeviceRow) -> ui::DeviceRow {
    ui::DeviceRow {
        id: text(value.id.as_str()),
        name: text(&value.name),
        kind: match value.kind {
            domain::DeviceKind::Phone => ui::DeviceKind::Phone,
            domain::DeviceKind::Computer => ui::DeviceKind::Computer,
            domain::DeviceKind::Speaker => ui::DeviceKind::Speaker,
            domain::DeviceKind::Tv => ui::DeviceKind::Tv,
            domain::DeviceKind::Car => ui::DeviceKind::Car,
            domain::DeviceKind::Other => ui::DeviceKind::Other,
        },
        active: value.active,
    }
}

pub fn play_state(value: PlaybackStatus) -> ui::PlayState {
    match value {
        PlaybackStatus::Idle => ui::PlayState::Idle,
        PlaybackStatus::Buffering => ui::PlayState::Buffering,
        PlaybackStatus::Playing => ui::PlayState::Playing,
        PlaybackStatus::Paused => ui::PlayState::Paused,
    }
}

/// `None` for the inner steps of a sheet, which are not entries of a menu.
pub fn menu_entry(entry: &view::MenuEntry) -> Option<ui::MenuEntry> {
    let action = match entry.action {
        view::ItemAction::Play => ui::Action::Play,
        view::ItemAction::PlayNext => ui::Action::PlayNext,
        view::ItemAction::AddToQueue => ui::Action::AddToQueue,
        view::ItemAction::ToggleLike => ui::Action::ToggleLike,
        view::ItemAction::AddToPlaylist => ui::Action::AddToPlaylist,
        view::ItemAction::RemoveFromPlaylist => ui::Action::RemoveFromPlaylist,
        view::ItemAction::StartRadio => ui::Action::StartRadio,
        view::ItemAction::GoToAlbum => ui::Action::GoToAlbum,
        view::ItemAction::GoToArtist => ui::Action::GoToArtist,
        view::ItemAction::EditPlaylist => ui::Action::EditPlaylist,
        view::ItemAction::DeletePlaylist => ui::Action::DeletePlaylist,
        view::ItemAction::AddTo(_)
        | view::ItemAction::NewPlaylistWithTrack
        | view::ItemAction::ConfirmDeletePlaylist => return None,
    };
    Some(ui::MenuEntry { action, active: entry.active })
}

pub fn item_action(value: ui::Action) -> view::ItemAction {
    match value {
        ui::Action::Play => view::ItemAction::Play,
        ui::Action::PlayNext => view::ItemAction::PlayNext,
        ui::Action::AddToQueue => view::ItemAction::AddToQueue,
        ui::Action::ToggleLike => view::ItemAction::ToggleLike,
        ui::Action::AddToPlaylist => view::ItemAction::AddToPlaylist,
        ui::Action::RemoveFromPlaylist => view::ItemAction::RemoveFromPlaylist,
        ui::Action::StartRadio => view::ItemAction::StartRadio,
        ui::Action::GoToAlbum => view::ItemAction::GoToAlbum,
        ui::Action::GoToArtist => view::ItemAction::GoToArtist,
        ui::Action::EditPlaylist => view::ItemAction::EditPlaylist,
        ui::Action::DeletePlaylist => view::ItemAction::DeletePlaylist,
    }
}

/// What the music is played from, and its name when it has one of its own.
pub fn origin(value: &view::Origin) -> (ui::Origin, SharedString) {
    match value {
        view::Origin::None => (ui::Origin::None, "".into()),
        view::Origin::Named(name) => (ui::Origin::Named, text(name)),
        view::Origin::LikedTracks => (ui::Origin::LikedTracks, "".into()),
        view::Origin::Radio => (ui::Origin::Radio, "".into()),
    }
}

/// Kind, name, count and problem of a notice.
pub fn notice(value: &Notice) -> (ui::NoticeKind, SharedString, i32, ui::Problem) {
    use ui::NoticeKind as Kind;
    let none = ui::Problem::None;
    match value {
        Notice::SwitchedToRemote => (Kind::SwitchedToRemote, "".into(), 0, none),
        Notice::NoRemoteDevice => (Kind::NoRemoteDevice, "".into(), 0, none),
        Notice::TrackUnavailable { title } => (Kind::TrackUnavailable, text(title), 0, none),
        Notice::AddedToQueue { count } => (Kind::AddedToQueue, "".into(), int(*count), none),
        Notice::PlaylistUpdated { name } => (Kind::PlaylistUpdated, text(name), 0, none),
        Notice::CacheCleared => (Kind::CacheCleared, "".into(), 0, none),
        Notice::InAppAccountDiffers => (Kind::InAppAccountDiffers, "".into(), 0, none),
        Notice::ActionFailed(error) => (Kind::ActionFailed, "".into(), 0, problem(error)),
    }
}

/// Both directions of enums that exist on both sides, checked for completeness by the compiler.
macro_rules! mirror {
    ($to:ident, $from:ident: $core:ty => $slint:ty { $($a:ident = $b:ident),+ $(,)? }) => {
        pub fn $to(value: $core) -> $slint {
            match value { $(<$core>::$a => <$slint>::$b),+ }
        }
        pub fn $from(value: $slint) -> $core {
            match value { $(<$slint>::$b => <$core>::$a),+ }
        }
    };
}

mirror!(tab_to_ui, tab: view::Tab => ui::Tab {
    Listen = Listen, Search = Search, Library = Library,
});
mirror!(search_filter_to_ui, search_filter: view::SearchFilter => ui::SearchFilter {
    All = All, Tracks = Tracks, Artists = Artists, Albums = Albums, Playlists = Playlists,
});
mirror!(library_filter_to_ui, library_filter: view::LibraryFilter => ui::LibraryFilter {
    All = All, Playlists = Playlists, Albums = Albums, Artists = Artists,
});
mirror!(library_sort_to_ui, library_sort: view::LibrarySort => ui::LibrarySort {
    Recent = Recent, Name = Name, Creator = Creator,
});
mirror!(mode_to_ui, mode: playback::PlaybackMode => ui::PlaybackMode {
    Automatic = Automatic, InApp = InApp, Remote = Remote,
});
mirror!(quality_to_ui, quality: ports::AudioQuality => ui::Quality {
    Low = Low, Normal = Normal, High = High,
});
mirror!(language_to_ui, language: Language => ui::Language {
    System = System, French = French, English = English,
});

pub fn repeat(value: RepeatMode) -> ui::Repeat {
    match value {
        RepeatMode::Off => ui::Repeat::Off,
        RepeatMode::All => ui::Repeat::All,
        RepeatMode::One => ui::Repeat::One,
    }
}

pub fn preset_to_ui(value: Option<domain::EqPreset>) -> ui::Preset {
    use domain::EqPreset as P;
    match value {
        None => ui::Preset::Custom,
        Some(P::Flat) => ui::Preset::Flat,
        Some(P::Bass) => ui::Preset::Bass,
        Some(P::Treble) => ui::Preset::Treble,
        Some(P::Voice) => ui::Preset::Voice,
        Some(P::Acoustic) => ui::Preset::Acoustic,
        Some(P::Electronic) => ui::Preset::Electronic,
        Some(P::Night) => ui::Preset::Night,
    }
}

pub fn preset(value: ui::Preset) -> Option<domain::EqPreset> {
    domain::EqPreset::ALL.into_iter().find(|preset| preset_to_ui(Some(*preset)) == value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_show_hours_only_when_there_are_some() {
        let shown = [0, 9, 185, 3_599, 3_729].map(|s| clock(Duration::from_secs(s)).to_string());
        assert_eq!(shown, ["0:00", "0:09", "3:05", "59:59", "1:02:09"]);
    }

    #[test]
    fn totals_are_rounded_to_the_minute() {
        let shown = [0, 40, 2_520, 3_900].map(|s| total(Duration::from_secs(s)).to_string());
        assert_eq!(shown, ["", "1 min", "42 min", "1 h 05"]);
    }

    #[test]
    fn progress_is_a_fraction_even_for_odd_durations() {
        let s = Duration::from_secs;
        assert!((fraction(s(30), s(120)) - 0.25).abs() < 1e-6);
        assert!(fraction(s(30), s(0)).abs() < 1e-6);
        assert!((fraction(s(130), s(120)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn every_preset_survives_the_round_trip() {
        for value in domain::EqPreset::ALL {
            assert_eq!(preset(preset_to_ui(Some(value))), Some(value));
        }
        assert_eq!(preset(ui::Preset::Custom), None);
    }
}
