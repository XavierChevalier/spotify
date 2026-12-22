//! Writes one view update into the globals of `state.slint`.

use sillon_presentation as view;
use sillon_presentation::{Route, ViewUpdate};
use slint::Global;

use crate::{
    convert::{self, art, busy, card, cards, int, model, text},
    covers, generated as ui, language,
};

pub fn apply(window: &ui::AppWindow, update: ViewUpdate) {
    match update {
        ViewUpdate::Shell(view) => shell(window, &view),
        ViewUpdate::Onboarding(view) => onboarding(window, &view),
        ViewUpdate::Home(view) => home(window, &view),
        ViewUpdate::Search(view) => search(window, &view),
        ViewUpdate::Library(view) => library(window, &view),
        ViewUpdate::Collection(view) => collection(window, view),
        ViewUpdate::Artist(view) => artist(window, &view),
        ViewUpdate::Player(view) => player(window, &view),
        ViewUpdate::Queue(view) => queue(window, &view),
        ViewUpdate::Lyrics(view) => lyrics(window, &view),
        ViewUpdate::Devices(view) => devices(window, &view),
        ViewUpdate::Sheet(view) => sheet(window, view.as_ref()),
        ViewUpdate::Settings(view) => settings(window, &view),
        ViewUpdate::Notice(view) => notice(window, view.as_ref()),
        // Handled by `RemoteView`: it concerns the system, not the window.
        ViewUpdate::LeaveApp => {}
    }
}

fn shell(window: &ui::AppWindow, view: &view::ShellView) {
    let shell = ui::Shell::get(window);
    shell.set_signed_in(view.signed_in);
    shell.set_tab(convert::tab_to_ui(view.tab));
    shell.set_page(match view.page {
        None => ui::Page::None,
        Some(Route::Album(_) | Route::Playlist(_) | Route::LikedTracks) => ui::Page::Collection,
        Some(Route::Artist(_)) => ui::Page::Artist,
        Some(Route::Settings) => ui::Page::Settings,
        Some(Route::Equalizer) => ui::Page::Equalizer,
    });
    shell.set_depth(int(view.depth));
    shell.set_player_open(view.player_open);
    shell.set_queue_open(view.queue_open);
    shell.set_lyrics_open(view.lyrics_open);
    let back_online = shell.get_offline() && !view.offline;
    shell.set_offline(view.offline);
    shell.set_refreshing(view.refreshing);
    if back_online {
        covers::retry(window);
    }
}

fn onboarding(window: &ui::AppWindow, view: &view::OnboardingView) {
    let onboarding = ui::Onboarding::get(window);
    onboarding.set_step(match view.step {
        view::OnboardingStep::ClientId => ui::OnboardingStep::ClientId,
        view::OnboardingStep::Authorizing => ui::OnboardingStep::Authorizing,
        view::OnboardingStep::Playback => ui::OnboardingStep::Playback,
    });
    onboarding.set_unanswered(view.unanswered);
    onboarding.set_client_id(text(&view.client_id));
    onboarding.set_client_id_valid(view.client_id_valid);
    onboarding.set_problem(view.error.as_ref().map_or(ui::Problem::None, convert::problem));
}

fn home(window: &ui::AppWindow, view: &view::HomeView) {
    let home = ui::Home::get(window);
    home.set_busy(busy(&view.busy));
    home.set_hour(view.hour.into());
    home.set_user_name(text(&view.user_name));
    home.set_sections(model(view.sections.iter().map(|section| ui::Section {
        kind: match section.kind {
            view::HomeSectionKind::Resume => ui::SectionKind::Resume,
            view::HomeSectionKind::RecentlyPlayed => ui::SectionKind::RecentlyPlayed,
            view::HomeSectionKind::OnRepeat => ui::SectionKind::OnRepeat,
            view::HomeSectionKind::YourArtists => ui::SectionKind::YourArtists,
            view::HomeSectionKind::Rediscover => ui::SectionKind::Rediscover,
        },
        cards: cards(&section.cards),
    })));
}

fn search(window: &ui::AppWindow, view: &view::SearchView) {
    let search = ui::Search::get(window);
    search.set_busy(busy(&view.busy));
    // While typing, the field is ahead of the core: only a query chosen elsewhere replaces it.
    if search.get_query() != view.query.as_ref() && !search.get_editing() {
        search.set_query(text(&view.query));
    }
    search.set_filter(convert::search_filter_to_ui(view.filter));
    search.set_recent(model(view.recent.iter().map(|query| text(query))));
    search.set_has_best(view.best.is_some());
    search.set_best(view.best.as_ref().map(card).unwrap_or_default());
    search.set_tracks(model(view.tracks.iter().map(convert::track)));
    search.set_cards(cards(&view.cards));
    search.set_no_match(view.no_match);
    search.set_has_more(view.has_more);
    search.set_has_failed(view.has_failed);
}

fn library(window: &ui::AppWindow, view: &view::LibraryView) {
    let library = ui::Library::get(window);
    library.set_busy(busy(&view.busy));
    library.set_syncing(view.syncing);
    library.set_filter(convert::library_filter_to_ui(view.filter));
    library.set_sort(convert::library_sort_to_ui(view.sort));
    library.set_grid(view.grid);
    let liked = view.items.iter().find_map(|item| match item {
        view::LibraryItem::LikedTracks { count } => Some(*count),
        view::LibraryItem::Card(_) => None,
    });
    library.set_show_liked(liked.is_some());
    library.set_liked_count(int(liked.unwrap_or(0)));
    library.set_cards(model(view.items.iter().filter_map(|item| match item {
        view::LibraryItem::Card(value) => Some(card(value)),
        view::LibraryItem::LikedTracks { .. } => None,
    })));
}

fn collection(window: &ui::AppWindow, view: view::CollectionView) {
    let collection = ui::Collection::get(window);
    collection.set_busy(busy(&view.busy));
    let header = &view.header;
    collection.set_kind(match header.kind {
        view::CollectionKind::Album => ui::CollectionKind::Album,
        view::CollectionKind::Playlist => ui::CollectionKind::Playlist,
        view::CollectionKind::LikedTracks => ui::CollectionKind::Liked,
    });
    collection.set_uri(address(header.uri.as_ref()));
    collection.set_title(text(&header.title));
    collection.set_subtitle(convert::subtitle(&header.subtitle));
    collection.set_description(text(&header.description));
    collection.set_art(art(header.artwork.as_ref()));
    collection.set_track_count(int(header.track_count));
    collection.set_total(convert::total(header.total));
    collection.set_saved(header.saved);
    collection.set_editable(header.editable);
    collection.set_hidden_content(view.hidden_content);
    collection.set_playing(view.playing);
    collection.set_tracks(slint::ModelRc::new(LazyTracks(view.tracks)));
}

/// Converts a row when it is drawn: opening a list of 10 000 tracks costs the same as one of 10.
struct LazyTracks(std::sync::Arc<[view::TrackRow]>);

impl slint::Model for LazyTracks {
    type Data = ui::TrackRow;

    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn row_data(&self, row: usize) -> Option<Self::Data> {
        self.0.get(row).map(convert::track)
    }

    /// A new list replaces this one: it never changes.
    fn model_tracker(&self) -> &dyn slint::ModelTracker {
        &()
    }
}

fn artist(window: &ui::AppWindow, view: &view::ArtistView) {
    let artist = ui::Artist::get(window);
    artist.set_busy(busy(&view.busy));
    artist.set_uri(address(view.uri.as_ref()));
    artist.set_name(text(&view.name));
    artist.set_art(art(view.artwork.as_ref()));
    artist.set_followed(view.followed);
    artist.set_playing(view.playing);
    artist.set_popular(model(view.popular.iter().map(convert::track)));
    artist.set_albums(cards(&view.albums));
    artist.set_singles(cards(&view.singles));
    artist.set_related(cards(&view.related));
}

fn player(window: &ui::AppWindow, view: &view::PlayerView) {
    let player = ui::Player::get(window);
    player.set_visible(view.visible);
    player.set_state(convert::play_state(view.status));
    player.set_uri(address(view.uri.as_ref()));
    player.set_title(text(&view.title));
    player.set_artists(text(&view.artists));
    player.set_art(art(view.artwork.as_ref()));
    player.set_next_art(art(view.next_artwork.as_ref()));
    let (origin, name) = convert::origin(&view.origin);
    player.set_origin(origin);
    player.set_origin_name(name);
    player.set_length(view.duration.as_millis().try_into().unwrap_or(i64::MAX));
    player.set_progress(convert::fraction(view.position, view.duration));
    player.set_elapsed(convert::clock(view.position));
    let remaining = view.duration.saturating_sub(view.position);
    player.set_remaining(slint::format!("-{}", convert::clock(remaining)));
    player.set_liked(view.liked);
    player.set_shuffled(view.shuffled);
    player.set_repeat(convert::repeat(view.repeat));
    player.set_has_lyrics(view.has_lyrics);
    player.set_device(view.device.as_deref().map(text).unwrap_or_default());
    player.set_sleep_minutes(view.sleep_minutes.map_or(0, int));
    player.set_can_edit_queue(view.capabilities.edit_queue);
}

fn queue(window: &ui::AppWindow, view: &view::QueueView) {
    let queue = ui::Queue::get(window);
    queue.set_has_current(view.current.is_some());
    queue.set_current(view.current.as_ref().map(convert::track).unwrap_or_default());
    queue.set_upcoming(model(view.manual.iter().chain(&view.following).map(convert::queue_row)));
    queue.set_manual_count(int(view.manual.len()));
    queue.set_editable(view.editable);
}

fn lyrics(window: &ui::AppWindow, view: &view::LyricsView) {
    let lyrics = ui::Lyrics::get(window);
    lyrics.set_busy(busy(&view.busy));
    // The active line changes every few seconds: rebuilding the lines each time would restart
    // their fades.
    let shown = lyrics.get_lines();
    let same = slint::Model::row_count(&shown) == view.lines.len()
        && slint::Model::iter(&shown).zip(view.lines.iter()).all(|(a, b)| a == b.as_ref());
    if !same {
        lyrics.set_lines(model(view.lines.iter().map(|line| text(line))));
    }
    lyrics.set_synced(!view.starts.is_empty());
    lyrics.set_starts(model(view.starts.iter().map(|start| int(start.as_millis()))));
    lyrics.set_active(view.active.map_or(-1, int));
    lyrics.set_provider(text(&view.provider));
}

fn devices(window: &ui::AppWindow, view: &view::DevicesView) {
    let sheet = ui::Sheet::get(window);
    sheet.set_devices_busy(busy(&view.busy));
    sheet.set_can_play_here(view.here.is_some());
    sheet.set_plays_here(view.here == Some(true));
    sheet.set_devices(model(view.devices.iter().map(convert::device)));
}

fn sheet(window: &ui::AppWindow, view: Option<&view::SheetView>) {
    let sheet = ui::Sheet::get(window);
    // The kind comes last: it opens the sheet, which must already have its content. When
    // closing, the content stays while the sheet slides away.
    let kind = match view {
        None => ui::SheetKind::None,
        Some(view::SheetView::Actions { item, entries }) => {
            sheet.set_item(card(item));
            sheet.set_entries(model(entries.iter().filter_map(convert::menu_entry)));
            ui::SheetKind::Actions
        }
        Some(view::SheetView::PlaylistPicker { playlists }) => {
            sheet.set_playlists(cards(playlists));
            ui::SheetKind::PlaylistPicker
        }
        Some(view::SheetView::PlaylistEditor { name, description, creating }) => {
            sheet.set_name(text(name));
            sheet.set_description(text(description));
            sheet.set_creating(*creating);
            ui::SheetKind::PlaylistEditor
        }
        Some(view::SheetView::ConfirmDelete { name }) => {
            sheet.set_name(text(name));
            ui::SheetKind::ConfirmDelete
        }
        Some(view::SheetView::SleepTimer { .. }) => ui::SheetKind::SleepTimer,
        Some(view::SheetView::Devices) => ui::SheetKind::Devices,
    };
    sheet.set_kind(kind);
}

fn settings(window: &ui::AppWindow, view: &view::SettingsView) {
    let settings = ui::Settings::get(window);
    settings.set_user_name(text(&view.user_name));
    settings.set_avatar(art(view.avatar.as_ref()));
    settings.set_mode(convert::mode_to_ui(view.mode));
    settings.set_in_app_enabled(view.in_app_enabled);
    settings.set_in_app_refused(view.in_app_refused);
    settings.set_quality(convert::quality_to_ui(view.quality));
    settings.set_crossfade_seconds(int(view.crossfade.as_secs()));
    settings.set_normalize(view.normalize);
    settings.set_mono(view.mono);
    settings.set_autoplay(view.autoplay);
    settings.set_bands(model(view.equalizer.gains_db()));
    settings.set_preset(convert::preset_to_ui(view.preset));
    settings.set_language(convert::language_to_ui(view.language));
    language::select(view.language);
    settings.set_cache_limit_mb(int(view.cache_limit_mb));
    settings.set_version(text(view.version));
}

fn notice(window: &ui::AppWindow, view: Option<&view::NoticeView>) {
    let notice = ui::Notice::get(window);
    let Some(view) = view else {
        notice.set_kind(ui::NoticeKind::None);
        return;
    };
    let (kind, name, count, problem) = convert::notice(&view.notice);
    notice.set_text(name);
    notice.set_count(count);
    notice.set_problem(problem);
    notice.set_kind(kind);
    // Last: it makes the message read the values above.
    notice.set_id(int(view.id % 1_000_000));
}

fn address(uri: Option<&sillon_domain::MediaUri>) -> slint::SharedString {
    uri.map(|uri| slint::format!("{uri}")).unwrap_or_default()
}
