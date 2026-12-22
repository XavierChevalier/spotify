//! What fingers do, and what the app is asked for in return.

use std::time::Duration;

use i_slint_core::lengths::LogicalEdges;
use sillon_application::{Notice, ports::PortError};
use sillon_domain::EntryId;
use sillon_presentation::{
    ArtistView, BusyState, CollectionView, Intent, ItemAction, LibraryFilter, NoticeView,
    OnboardingStep, OnboardingView, Route, SearchFilter, SearchView, SheetView, ShellView, Tab,
    ViewUpdate,
};
use slint::LogicalPosition;

use crate::{content, looks::shell, stage::Stage};

type Test = fn(&mut Stage);

pub const ALL: &[(&str, Test)] = &[
    ("tapping_a_card_opens_its_page", tapping_a_card_opens_its_page),
    ("tabs_and_the_mini_player_answer", tabs_and_the_mini_player_answer),
    ("the_player_follows_the_finger", the_player_follows_the_finger),
    (
        "without_animations_everything_is_in_place_at_once",
        without_animations_everything_is_in_place_at_once,
    ),
    ("a_short_drag_does_not_close_the_player", a_short_drag_does_not_close_the_player),
    ("swiping_the_artwork_changes_track", swiping_the_artwork_changes_track),
    ("seeking_happens_when_the_finger_leaves", seeking_happens_when_the_finger_leaves),
    ("a_row_plays_and_its_menu_opens", a_row_plays_and_its_menu_opens),
    ("scrolling_does_not_tap", scrolling_does_not_tap),
    ("a_dragged_queue_row_moves", a_dragged_queue_row_moves),
    ("a_sheet_closes_by_tapping_outside_or_dragging", a_sheet_closes),
    ("typing_searches", typing_searches),
    ("filters_of_the_library", filters_of_the_library),
    ("a_notice_leaves_by_itself", a_notice_leaves_by_itself),
    ("nothing_answers_behind_the_player", nothing_answers_behind_the_player),
    ("a_slow_press_is_a_press", a_slow_press_is_a_press),
    ("the_lyrics_follow_again_after_a_touch", the_lyrics_follow_again_after_a_touch),
    ("the_end_of_the_results_asks_for_more", the_end_of_the_results_asks_for_more),
    ("results_that_do_not_grow_are_left_alone", results_that_do_not_grow_are_left_alone),
    ("waiting_never_covers_the_header_of_a_page", waiting_never_covers_the_header_of_a_page),
    ("the_page_of_the_browser_can_be_opened_again", the_page_of_the_browser_can_be_opened_again),
    ("side_bars_cover_no_button", side_bars_cover_no_button),
    ("a_sheet_scrolls_in_a_short_window", a_sheet_scrolls_in_a_short_window),
    ("a_sheet_opens_at_its_top", a_sheet_opens_at_its_top),
    ("every_playlist_can_be_chosen", every_playlist_can_be_chosen),
    ("the_player_fits_in_a_short_window", the_player_fits_in_a_short_window),
    ("pulling_a_page_down_refreshes_it", pulling_a_page_down_refreshes_it),
    ("a_small_or_late_pull_does_nothing", a_small_or_late_pull_does_nothing),
    ("a_finger_that_rests_can_still_scroll", a_finger_that_rests_can_still_scroll),
];

fn at(x: f32, y: f32) -> LogicalPosition {
    LogicalPosition::new(x, y)
}

fn below(from: LogicalPosition, distance: f32) -> LogicalPosition {
    at(from.x, from.y + distance)
}

fn beside(from: LogicalPosition, distance: f32) -> LogicalPosition {
    at(from.x + distance, from.y)
}

const SLOWLY: Duration = Duration::from_millis(600);

/// The home page, with music.
fn home(stage: &Stage) {
    stage.draw(ViewUpdate::Player(content::player()));
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
}

fn player(stage: &Stage, shell: ShellView) {
    home(stage);
    stage.draw(ViewUpdate::Shell(ShellView { player_open: true, ..shell }));
    stage.settle();
}

fn album(stage: &Stage) {
    home(stage);
    stage.draw(ViewUpdate::Collection(content::collection()));
    let page = Some(Route::Album("salins".into()));
    stage.draw(ViewUpdate::Shell(ShellView { page, depth: 1, ..shell() }));
    stage.settle();
}

fn tapping_a_card_opens_its_page(stage: &mut Stage) {
    home(stage);
    stage.tap("Salins");
    assert_eq!(stage.intents(), [Intent::Open(Route::Album("Salins".into()))]);
    stage.tap("Settings");
    assert_eq!(stage.intents(), [Intent::Open(Route::Settings)]);
}

fn tabs_and_the_mini_player_answer(stage: &mut Stage) {
    home(stage);
    stage.tap("Library");
    stage.tap("Pause");
    stage.tap("Next track");
    stage.tap("Open the player: Marées basses, Ondine Varel");
    assert_eq!(
        stage.intents(),
        [
            Intent::SelectTab(Tab::Library),
            Intent::TogglePlay,
            Intent::Next,
            Intent::SetPlayerOpen(true),
        ]
    );
}

fn the_player_follows_the_finger(stage: &mut Stage) {
    player(stage, shell());
    let top = stage.center_of("Close the player");
    for (place, height) in [("the artwork", 330.0), ("the title", 575.0)] {
        let start = at(150.0, height);
        // A finger never goes perfectly straight.
        let end = beside(below(start, 200.0), 25.0);
        stage.slide(start, end, SLOWLY);
        let moved = stage.center_of("Close the player").y - top.y;
        assert!((185.0..=201.0).contains(&moved), "from {place}: moved by {moved}");
        assert_eq!(stage.intents(), [], "nothing is decided before the finger leaves");

        stage.release(end);
        assert_eq!(stage.intents(), [Intent::SetPlayerOpen(false)], "from {place}");
        stage.settle();
    }
}

fn without_animations_everything_is_in_place_at_once(stage: &mut Stage) {
    home(stage);
    stage.ui().reduce_motion(true);
    stage.draw(ViewUpdate::Shell(ShellView { player_open: true, ..shell() }));
    stage.wait(Duration::from_millis(16));
    let early = stage.center_of("Close the player");
    stage.settle();
    assert_eq!(early, stage.center_of("Close the player"));

    stage.draw(ViewUpdate::Shell(shell()));
    stage.settle();
    let before = stage.picture();
    stage.slide(PULLED, below(PULLED, 160.0), SLOWLY);
    assert!(stage.picture() != before, "what follows the finger still does");
    stage.release(below(PULLED, 160.0));
    stage.wait(Duration::from_millis(16));
    assert!(stage.picture() == before, "nothing is left of the gesture");

    stage.draw(ViewUpdate::Shell(ShellView { refreshing: true, ..shell() }));
    stage.wait(Duration::from_millis(16));
    let waiting = stage.picture();
    assert!(waiting != before, "the answer is awaited");
    stage.wait(Duration::from_millis(100));
    assert!(stage.picture() == waiting, "what waits is shown without turning");
}

fn a_short_drag_does_not_close_the_player(stage: &mut Stage) {
    player(stage, shell());
    let top = stage.center_of("Close the player");
    let start = at(195.0, top.y + 60.0);
    stage.swipe(start, below(start, 40.0), SLOWLY);
    stage.settle();
    assert_eq!(stage.intents(), []);
    let back = (stage.center_of("Close the player").y - top.y).abs();
    assert!(back < 0.5, "it comes back to its place, {back} away");
}

fn swiping_the_artwork_changes_track(stage: &mut Stage) {
    player(stage, shell());
    let artwork = at(195.0, 330.0);
    stage.swipe(artwork, beside(artwork, -150.0), SLOWLY);
    assert_eq!(stage.intents(), [Intent::Next]);
    stage.settle();
    stage.swipe(artwork, beside(artwork, 150.0), SLOWLY);
    assert_eq!(stage.intents(), [Intent::Previous]);
    stage.settle();
    stage.swipe(artwork, beside(artwork, 30.0), SLOWLY);
    assert_eq!(stage.intents(), [], "too short to mean it");
}

fn seeking_happens_when_the_finger_leaves(stage: &mut Stage) {
    player(stage, shell());
    let bar = stage.element("Position");
    let (left, width) = (bar.absolute_position().x, bar.size().width);
    let middle = stage.center_of("Position");
    stage.slide(at(left + width * 0.2, middle.y), at(left + width * 0.75, middle.y), SLOWLY);
    assert_eq!(stage.intents(), []);
    stage.release(at(left + width * 0.75, middle.y));
    let [Intent::SeekTo(position)] = stage.intents()[..] else { panic!("one seek") };
    let expected = content::player().duration.mul_f32(0.75);
    assert!(position.abs_diff(expected) < Duration::from_secs(5), "{position:?}");
}

fn a_row_plays_and_its_menu_opens(stage: &mut Stage) {
    album(stage);
    stage.tap("Ligne d’eau, Ondine Varel");
    assert_eq!(stage.intents(), [Intent::PlayRow(0)]);
    stage.tap("More actions for Sel gris");
    let third = content::tracks()[2].uri.clone();
    assert_eq!(stage.intents(), [Intent::ShowActions(third.clone())]);
    let row = stage.center_of("Sel gris, Ondine Varel, Kora Lindqvar");
    stage.hold(row, Duration::from_secs(1));
    assert_eq!(stage.intents(), [Intent::ShowActions(third)], "a long press does the same");
}

fn scrolling_does_not_tap(stage: &mut Stage) {
    album(stage);
    let row = stage.center_of("Sel gris, Ondine Varel, Kora Lindqvar");
    stage.swipe(row, below(row, -200.0), Duration::from_millis(200));
    stage.settle();
    assert_eq!(stage.intents(), []);
    let moved = row.y - stage.center_of("Sel gris, Ondine Varel, Kora Lindqvar").y;
    assert!(moved > 100.0, "the page scrolled by {moved}");
}

fn a_dragged_queue_row_moves(stage: &mut Stage) {
    stage.draw(ViewUpdate::Queue(content::queue()));
    player(stage, ShellView { queue_open: true, ..shell() });
    let titles: Vec<_> =
        content::queue().following.iter().map(|(_, row)| row.title.clone()).collect();
    let handle = stage.center_of(&format!("Move {}", titles[0]));
    let last = stage.center_of(&format!("Move {}", titles[2]));
    stage.swipe(handle, below(last, 10.0), SLOWLY);
    let [Intent::QueueMove { entry, to }] = stage.intents()[..] else { panic!("one move") };
    assert_eq!((entry, to), (EntryId(3), 4));
    stage.tap(&format!("Remove {}", titles[1]));
    assert_eq!(stage.intents(), [Intent::QueueRemove(EntryId(4))]);
}

fn a_sheet_closes(stage: &mut Stage) {
    home(stage);
    let open = || stage.draw(ViewUpdate::Sheet(Some(content::actions())));
    open();
    stage.settle();
    stage.tap("Play next");
    assert_eq!(stage.intents(), [Intent::Act(ItemAction::PlayNext)]);
    stage.tap_at(at(195.0, 60.0));
    assert_eq!(stage.intents(), [Intent::CloseSheet]);

    let menu = stage.element("Menu").absolute_position();
    let grip = at(195.0, menu.y + 14.0);
    stage.swipe(grip, below(grip, 260.0), Duration::from_millis(200));
    assert_eq!(stage.intents(), [Intent::CloseSheet]);
    stage.draw(ViewUpdate::Sheet(None));
    stage.settle();
    stage.tap("Salins");
    assert_eq!(stage.intents().len(), 1, "the page answers again");
}

fn typing_searches(stage: &mut Stage) {
    stage.draw(ViewUpdate::Search(content::recent_searches()));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Search, ..shell() }));
    stage.settle();
    stage.tap("verre dépoli");
    let chosen = stage.intents();
    assert!(matches!(chosen[..], [Intent::RecentSearchTapped(1)]), "{chosen:?}");

    let field = stage.center_of("Tracks, artists, albums, playlists");
    stage.tap_at(field);
    stage.write("été");
    let typed: Vec<_> = stage.intents();
    let last = typed.last().expect("something was typed");
    assert!(matches!(last, Intent::QueryChanged(text) if &**text == "été"), "{typed:?}");
}

fn filters_of_the_library(stage: &mut Stage) {
    stage.draw(ViewUpdate::Library(content::library()));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Library, ..shell() }));
    stage.settle();
    stage.tap("Albums");
    stage.tap("Liked tracks");
    assert_eq!(
        stage.intents(),
        [Intent::SetLibraryFilter(LibraryFilter::Albums), Intent::Open(Route::LikedTracks)]
    );
}

fn a_notice_leaves_by_itself(stage: &mut Stage) {
    home(stage);
    let notice = NoticeView { id: 7, notice: Notice::AddedToQueue { count: 1 } };
    stage.draw(ViewUpdate::Notice(Some(notice)));
    stage.wait(Duration::from_secs(1));
    assert!(stage.shows("Added to the queue"));
    stage.wait(Duration::from_secs(4));
    assert_eq!(stage.intents(), [Intent::DismissNotice]);
}

fn nothing_answers_behind_the_player(stage: &mut Stage) {
    home(stage);
    let card = stage.center_of("Salins");
    let library = stage.center_of("Library");
    stage.draw(ViewUpdate::Shell(ShellView { player_open: true, ..shell() }));
    stage.settle();
    for behind in [card, library] {
        stage.tap_at(behind);
        let asked = stage.intents();
        assert!(
            !asked.iter().any(|it| matches!(it, Intent::Open(_) | Intent::SelectTab(_))),
            "{asked:?}"
        );
    }
}

/// Some people cannot press quickly.
fn a_slow_press_is_a_press(stage: &mut Stage) {
    let slowly = Duration::from_secs(1);
    home(stage);
    stage.hold(stage.center_of("Pause"), slowly);
    assert_eq!(stage.intents(), [Intent::TogglePlay]);

    let playlists = vec![content::album("Brumes", "Camille")];
    let uri = playlists[0].uri.clone();
    stage.draw(ViewUpdate::Sheet(Some(SheetView::PlaylistPicker { playlists })));
    stage.settle();
    stage.hold(stage.center_of("Brumes, Album · Camille · 2024"), slowly);
    assert_eq!(stage.intents(), [Intent::Act(ItemAction::AddTo(uri))]);
    stage.draw(ViewUpdate::Sheet(None));

    stage.draw(ViewUpdate::Queue(content::queue()));
    player(stage, ShellView { queue_open: true, ..shell() });
    stage.hold(stage.center_of("Ligne d’eau, Ondine Varel"), slowly);
    assert_eq!(stage.intents(), [Intent::QueueJump(EntryId(1))]);
}

fn the_lyrics_follow_again_after_a_touch(stage: &mut Stage) {
    let top_of = |line: usize| stage.extent_of(&format!("Vers inventé {line}")).0;
    let sing = |line| {
        stage.draw(ViewUpdate::Lyrics(content::long_lyrics(line)));
        stage.settle();
    };
    let third = 200.0..350.0;
    sing(Some(10));
    player(stage, ShellView { player_open: true, lyrics_open: true, ..shell() });
    assert!(third.contains(&top_of(10)), "at {}", top_of(10));

    let middle = at(195.0, 500.0);
    stage.swipe(middle, below(middle, -100.0), SLOWLY);
    stage.wait(Duration::from_secs(1));
    let before = top_of(12);
    sing(Some(11));
    assert!((top_of(12) - before).abs() < 1.0, "the reader keeps the page for a while");

    stage.wait(Duration::from_secs(5));
    sing(Some(20));
    assert!(third.contains(&top_of(20)), "at {}", top_of(20));

    // The next track begins with some music.
    sing(None);
    assert!((50.0..200.0).contains(&top_of(0)), "it starts from its first line");
}

/// Results of the tracks filter, with more to come.
fn found(rows: usize) -> SearchView {
    let tracks = content::tracks().iter().cycle().take(rows).cloned().collect();
    let filter = SearchFilter::Tracks;
    SearchView { query: "mar".into(), filter, tracks, has_more: true, ..SearchView::default() }
}

fn results(stage: &Stage, view: SearchView) {
    stage.draw(ViewUpdate::Search(view));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Search, ..shell() }));
    stage.settle();
}

fn the_end_of_the_results_asks_for_more(stage: &mut Stage) {
    results(stage, found(40));
    assert_eq!(stage.intents(), [], "the end is far");
    let start = at(195.0, 700.0);
    for _ in 0..6 {
        stage.swipe(start, below(start, -500.0), Duration::from_millis(200));
        stage.wait(Duration::from_secs(1));
    }
    assert!(stage.intents().contains(&Intent::LoadMore));
    // The next page fails, with the list at its very end.
    for _ in 0..2 {
        results(stage, SearchView { has_more: false, ..found(40) });
        results(stage, found(40));
        stage.let_pass(Duration::from_mins(1));
        assert_eq!(stage.intents(), [], "it is not asked for again by itself");
        stage.swipe(start, below(start, -500.0), Duration::from_millis(200));
        stage.settle();
        assert_eq!(stage.intents(), [Intent::LoadMore], "the user asks again");
    }
    results(stage, SearchView { has_more: false, ..found(50) });
    stage.intents();
    stage.swipe(start, below(start, -500.0), Duration::from_millis(200));
    stage.settle();
    assert_eq!(stage.intents(), [], "there is nothing more");
}

/// A page of results may hold nothing for the chosen filter. Asking again and again would only
/// exhaust the patience of the service.
fn results_that_do_not_grow_are_left_alone(stage: &mut Stage) {
    results(stage, found(3));
    assert_eq!(stage.intents(), [Intent::LoadMore], "three results leave room for others");
    results(stage, SearchView { has_more: false, ..found(3) });
    results(stage, found(3));
    assert_eq!(stage.intents(), [], "the next page brought nothing");
    // Nothing is left to scroll, but the user may still want more. As often as they like.
    let start = at(195.0, 600.0);
    for _ in 0..2 {
        stage.swipe(start, below(start, -200.0), SLOWLY);
        stage.settle();
        assert_eq!(stage.intents(), [Intent::LoadMore], "once for the whole gesture");
        results(stage, SearchView { has_more: false, ..found(3) });
        results(stage, found(3));
        assert_eq!(stage.intents(), [], "it failed, or brought nothing again");
    }
    results(stage, SearchView { has_failed: true, ..found(2) });
    assert_eq!(stage.intents(), [], "a service that fails is left alone from the first page");
    stage.swipe(start, below(start, -200.0), SLOWLY);
    stage.settle();
    assert_eq!(stage.intents(), [Intent::LoadMore], "unless the user asks");
    results(stage, found(3));
    stage.intents();

    stage.tap_at(stage.field("Tracks, artists, albums, playlists"));
    stage.write("é");
    stage.settle();
    assert_eq!(stage.intents(), [Intent::QueryChanged("maré".into())], "not for the old query");
    results(stage, SearchView { has_more: false, ..found(3) });
    results(stage, found(3));
    assert_eq!(stage.intents(), [Intent::LoadMore], "another query starts over");

    let filter = SearchFilter::Albums;
    let cards = ["Brumes", "Salins", "Verre"].map(|name| content::album(name, "Ondine Varel"));
    let cards = cards.to_vec();
    results(stage, SearchView { filter, cards, tracks: Vec::new(), ..found(3) });
    assert_eq!(stage.intents(), [Intent::LoadMore], "another filter starts over");
}

/// `content` stands for what waits, failed or is empty: it must not hide `header`.
fn is_below_the_header(stage: &Stage, header: &str, content: &str) {
    let (_, header) = stage.extent_of(header);
    let (top, _) = stage.extent_of(content);
    assert!(top >= header, "{content:?} at {top}, header down to {header}");
}

fn waiting_never_covers_the_header_of_a_page(stage: &mut Stage) {
    stage.draw(ViewUpdate::Player(content::player()));
    let show = |route, update| {
        stage.draw(update);
        stage.draw(ViewUpdate::Shell(ShellView { page: Some(route), depth: 1, ..shell() }));
        stage.settle();
    };
    let failed = || BusyState::Failed(PortError::Offline);
    let try_again = || {
        let start = at(180.0, 440.0);
        stage.swipe(start, below(start, -340.0), SLOWLY);
        stage.settle();
        let (_, end) = stage.extent_of("Try again");
        let (dock, _) = stage.extent_of("Open the player: Marées basses, Ondine Varel");
        assert!(end <= dock, "the button goes down to {end}, behind the dock at {dock}");
        stage.tap("Try again");
        assert_eq!(stage.intents(), [Intent::Refresh]);
    };
    for (width, height, covered) in [
        (360.0, 640.0, LogicalEdges::new(24.0, 48.0, 0.0, 0.0)),
        (390.0, 844.0, LogicalEdges::default()),
    ] {
        stage.resize(width, height, covered);
        for known in [content::collection(), content::wordy_playlist()] {
            let page = |busy| {
                let view = CollectionView { busy, tracks: [].into(), ..known.clone() };
                show(Route::Album("salins".into()), ViewUpdate::Collection(view));
            };
            page(BusyState::Loading);
            is_below_the_header(stage, "Shuffle", "Loading");
            page(failed());
            is_below_the_header(stage, "Shuffle", "You are offline.");
            try_again();

            let mut empty = CollectionView { tracks: [].into(), ..known.clone() };
            empty.header.track_count = 0;
            show(Route::Album("salins".into()), ViewUpdate::Collection(empty));
            is_below_the_header(stage, "Shuffle", "No tracks yet.");
        }
        let page = |busy| {
            let view = ArtistView { busy, ..content::awaited_artist() };
            show(Route::Artist("ondine".into()), ViewUpdate::Artist(view));
        };
        page(BusyState::Loading);
        is_below_the_header(stage, "Following", "Loading");
        page(failed());
        is_below_the_header(stage, "Following", "You are offline.");
        try_again();
    }
}

fn the_page_of_the_browser_can_be_opened_again(stage: &mut Stage) {
    let waiting = |unanswered| {
        let step = OnboardingStep::Authorizing;
        stage.draw(ViewUpdate::Onboarding(OnboardingView {
            step,
            unanswered,
            ..OnboardingView::default()
        }));
        stage.settle();
    };
    stage.draw(ViewUpdate::Shell(ShellView::default()));
    waiting(false);
    assert!(!stage.shows("Open the page again"), "the first one may still answer");
    waiting(true);
    stage.tap("Open the page again");
    stage.tap("Cancel");
    assert_eq!(stage.intents(), [Intent::SignIn, Intent::CancelSignIn]);
}

fn side_bars_cover_no_button(stage: &mut Stage) {
    album(stage);
    stage.resize(844.0, 390.0, LogicalEdges::new(0.0, 0.0, 40.0, 48.0));
    stage.settle();
    let start = at(400.0, 200.0);
    for _ in 0..2 {
        stage.swipe(start, below(start, -150.0), SLOWLY);
    }
    stage.settle();
    let button = stage.element("More actions for Ligne d’eau");
    let right = button.absolute_position().x + button.size().width;
    assert!(right <= 844.0 - 48.0, "the button ends at {right}");
    let left = stage.element("Back").absolute_position().x;
    assert!(left >= 40.0, "the button starts at {left}");
}

fn a_sheet_scrolls_in_a_short_window(stage: &mut Stage) {
    home(stage);
    stage.resize(390.0, 360.0, LogicalEdges::new(30.0, 20.0, 0.0, 0.0));
    stage.draw(ViewUpdate::Sheet(Some(content::actions())));
    stage.settle();
    let (top, _) = stage.extent_of("Menu");
    assert!(top > 30.0, "the sheet starts at {top}, behind the bar of the system");
    stage.tap("Play next");
    assert_eq!(stage.intents(), [Intent::Act(ItemAction::PlayNext)]);

    let start = at(195.0, 320.0);
    stage.swipe(start, below(start, -220.0), SLOWLY);
    stage.settle();
    let (_, bottom) = stage.extent_of("Go to the artist");
    assert!(bottom <= 340.0, "the last entry ends at {bottom}");
    stage.tap("Go to the artist");
    assert_eq!(stage.intents(), [Intent::Act(ItemAction::GoToArtist)]);

    let grip = at(195.0, top + 14.0);
    stage.swipe(grip, below(grip, 200.0), Duration::from_millis(200));
    assert_eq!(stage.intents(), [Intent::CloseSheet]);
    stage.tap_at(at(195.0, 35.0));
    assert_eq!(stage.intents(), [Intent::CloseSheet], "there is room left to tap outside");
}

fn a_sheet_opens_at_its_top(stage: &mut Stage) {
    home(stage);
    stage.resize(390.0, 360.0, LogicalEdges::new(30.0, 20.0, 0.0, 0.0));
    let open = |view: SheetView| {
        stage.draw(ViewUpdate::Sheet(Some(view)));
        stage.settle();
    };
    let start = at(195.0, 320.0);
    let scroll = || stage.swipe(start, below(start, -50.0), SLOWLY);

    open(content::actions());
    let first = stage.extent_of("Play next");
    scroll();
    assert!(stage.extent_of("Play next") != first, "the menu scrolled");
    stage.draw(ViewUpdate::Sheet(None));
    stage.settle();
    open(content::actions());
    assert_eq!(stage.extent_of("Play next"), first);

    // One sheet leads to the other.
    scroll();
    open(picker());
    let first = stage.extent_of(&playlist(0));
    assert!(first.0 > stage.extent_of("New playlist").1 - 1.0);
    scroll();
    assert!(stage.extent_of(&playlist(0)) != first, "the playlists scrolled");
    // Opened again before it has finished to leave.
    stage.draw(ViewUpdate::Sheet(None));
    stage.wait(Duration::from_millis(100));
    open(picker());
    assert_eq!(stage.extent_of(&playlist(0)), first);
}

const PLAYLISTS: usize = 20;

fn picker() -> SheetView {
    let playlists = (0..PLAYLISTS).map(|n| content::album(&format!("Liste{n}"), "Camille"));
    SheetView::PlaylistPicker { playlists: playlists.collect() }
}

fn playlist(number: usize) -> String {
    format!("Liste{number}, Album · Camille · 2024")
}

fn every_playlist_can_be_chosen(stage: &mut Stage) {
    home(stage);
    let last = content::album(&format!("Liste{}", PLAYLISTS - 1), "Camille").uri;
    for (width, height, covered) in [
        // Side by side with another app, above or below it.
        (360.0, 390.0, LogicalEdges::new(24.0, 0.0, 0.0, 0.0)),
        (360.0, 390.0, LogicalEdges::new(0.0, 48.0, 0.0, 0.0)),
        (390.0, 844.0, LogicalEdges::default()),
    ] {
        stage.resize(width, height, covered);
        stage.draw(ViewUpdate::Sheet(Some(picker())));
        stage.settle();
        assert!(stage.shows(&playlist(0)) && !stage.shows(&playlist(PLAYLISTS - 1)));
        let title = stage.center_of("Add to a playlist");
        for _ in 0..15 {
            let start = at(180.0, height - covered.bottom - 30.0);
            stage.swipe(start, below(start, -100.0), Duration::from_millis(100));
            stage.wait(Duration::from_millis(200));
        }
        stage.settle();
        assert!(stage.shows(&playlist(PLAYLISTS - 1)), "{height}: the end is out of reach");
        let (_, bottom) = stage.extent_of(&playlist(PLAYLISTS - 1));
        let end = height - covered.bottom;
        assert!(bottom <= end, "{height}: the last playlist ends at {bottom}, not at {end}");
        stage.tap(&playlist(PLAYLISTS - 1));
        assert_eq!(stage.intents(), [Intent::Act(ItemAction::AddTo(last.clone()))], "{height}");

        stage.swipe(title, below(title, 150.0), SLOWLY);
        assert_eq!(stage.intents(), [Intent::CloseSheet], "{height}: dragged by its title");
        stage.draw(ViewUpdate::Sheet(None));
        stage.settle();
    }
}

fn the_player_fits_in_a_short_window(stage: &mut Stage) {
    player(stage, shell());
    for (width, height, covered) in [
        (360.0, 640.0, LogicalEdges::new(24.0, 48.0, 0.0, 0.0)),
        (360.0, 390.0, LogicalEdges::new(28.0, 0.0, 0.0, 0.0)),
        (360.0, 390.0, LogicalEdges::new(24.0, 48.0, 0.0, 0.0)),
    ] {
        stage.resize(width, height, covered);
        stage.settle();
        let mut above = ("the system bar", covered.top);
        for part in ["Close the player", "Marées basses", "Position", "Previous track", "Queue"] {
            let (top, bottom) = stage.extent_of(part);
            let (name, end) = above;
            assert!(top >= end - 0.5, "{height}: {part} starts at {top}, {name} ends at {end}");
            above = (part, bottom);
        }
        let end = height - covered.bottom;
        assert!(above.1 <= end, "{height}: the last row ends at {}, not at {end}", above.1);
        for (button, intent) in [
            ("Pause", Intent::TogglePlay),
            ("Next track", Intent::Next),
            ("Queue", Intent::SetQueueOpen(true)),
        ] {
            stage.tap(button);
            assert_eq!(stage.intents(), [intent], "{height}: {button}");
        }
    }
}

/// The pages that can be pulled down.
fn pages() -> Vec<(&'static str, ShellView, ViewUpdate)> {
    let over = |route| ShellView { page: Some(route), depth: 1, ..shell() };
    vec![
        ("home", shell(), ViewUpdate::Home(content::home())),
        (
            "library",
            ShellView { tab: Tab::Library, ..shell() },
            ViewUpdate::Library(content::library()),
        ),
        (
            "album",
            over(Route::Album("salins".into())),
            ViewUpdate::Collection(content::collection()),
        ),
        (
            "artist",
            over(Route::Artist("ondine".into())),
            ViewUpdate::Artist(content::artist_page()),
        ),
    ]
}

const PULLED: LogicalPosition = LogicalPosition::new(300.0, 320.0);

fn pulling_a_page_down_refreshes_it(stage: &mut Stage) {
    for (name, shell, update) in pages() {
        stage.draw(update);
        stage.draw(ViewUpdate::Shell(shell.clone()));
        stage.settle();
        let before = stage.picture();
        // A finger never goes perfectly straight.
        let end = beside(below(PULLED, 160.0), 20.0);
        stage.slide(PULLED, end, SLOWLY);
        assert_eq!(stage.intents(), [], "{name}: nothing is decided before the finger leaves");
        assert!(stage.picture() != before, "{name}: the page shows that it was understood");

        stage.release(end);
        stage.draw(ViewUpdate::Shell(ShellView { refreshing: true, ..shell.clone() }));
        stage.settle();
        assert_eq!(stage.intents(), [Intent::Refresh], "{name}");
        let waiting = stage.picture();
        assert!(waiting != before, "{name}: the answer is awaited");
        stage.wait(Duration::from_millis(100));
        assert!(stage.picture() != waiting, "{name}: it turns");

        stage.draw(ViewUpdate::Shell(shell));
        stage.settle();
        assert!(stage.picture() == before, "{name}: nothing is left of the gesture");
    }
}

fn a_small_or_late_pull_does_nothing(stage: &mut Stage) {
    for (name, shell, update) in pages() {
        stage.draw(update);
        stage.draw(ViewUpdate::Shell(shell));
        stage.settle();
        stage.swipe(PULLED, below(PULLED, 40.0), SLOWLY);
        assert_eq!(stage.intents(), [], "{name}: too short to mean it");
        stage.hover(PULLED, below(PULLED, 300.0));
        assert_eq!(stage.intents(), [], "{name}: a mouse that only passes pulls nothing");
        stage.swipe(PULLED, at(PULLED.x - 250.0, PULLED.y + 6.0), SLOWLY);
        assert_eq!(stage.intents(), [], "{name}: sideways");
        // Back to where it started: the user changed their mind.
        stage.slide(PULLED, below(PULLED, 160.0), SLOWLY);
        for step in [80.0, 0.0, -20.0] {
            stage.drag_to(below(PULLED, step));
        }
        stage.release(below(PULLED, -20.0));
        stage.settle();
        assert_eq!(stage.intents(), [], "{name}: taken back");
    }
    album(stage);
    stage.swipe(PULLED, below(PULLED, -250.0), SLOWLY);
    stage.settle();
    stage.swipe(PULLED, below(PULLED, 160.0), SLOWLY);
    assert_eq!(stage.intents(), [], "the top of the page was still far");
}

fn a_finger_that_rests_can_still_scroll(stage: &mut Stage) {
    album(stage);
    let cover = at(195.0, 180.0);
    let before = stage.center_of("Shuffle").y;
    stage.rest_then_slide(cover, below(cover, -100.0), Duration::from_millis(800));
    stage.settle();
    let moved = before - stage.center_of("Shuffle").y;
    assert!(moved > 60.0, "the page scrolled by {moved}");
}
