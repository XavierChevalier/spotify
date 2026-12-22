//! What fingers do, and what the app is asked for in return.

use std::time::Duration;

use sillon_application::Notice;
use sillon_domain::EntryId;
use sillon_presentation::{
    Intent, ItemAction, LibraryFilter, NoticeView, Route, ShellView, Tab, ViewUpdate,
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
