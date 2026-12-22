//! Writing: what the keyboard covers, and what the fields contain.

use std::time::Duration;

use i_slint_core::lengths::LogicalEdges;
use sillon_presentation::{Intent, SearchView, SheetView, ShellView, Tab, ViewUpdate};
use slint::LogicalPosition;

use crate::{content, looks::shell, stage::Stage};

type Test = fn(&mut Stage);

pub const ALL: &[(&str, Test)] = &[
    ("the_keyboard_lifts_the_playlist_editor", the_keyboard_lifts_the_playlist_editor),
    (
        "the_editor_scrolls_when_the_keyboard_leaves_no_room",
        the_editor_scrolls_when_the_keyboard_leaves_no_room,
    ),
    ("a_sheet_closes_the_keyboard_behind_it", a_sheet_closes_the_keyboard_behind_it),
    ("a_new_playlist_starts_blank", a_new_playlist_starts_blank),
    ("a_recent_search_fills_the_field_in_use", a_recent_search_fills_the_field_in_use),
];

fn new_playlist() -> ViewUpdate {
    let (name, description) = ("".into(), "".into());
    ViewUpdate::Sheet(Some(SheetView::PlaylistEditor { name, description, creating: true }))
}

fn the_keyboard_lifts_the_playlist_editor(stage: &mut Stage) {
    stage.draw(new_playlist());
    stage.settle();
    stage.tap_at(stage.field("Name"));
    stage.open_keyboard(300.0);
    stage.settle();
    for part in ["Description", "Create"] {
        let (top, bottom) = stage.extent_of(part);
        assert!(top > 0.0 && bottom <= 544.0, "{part} goes from {top} to {bottom}");
    }
    stage.write("Pluie");
    stage.tap("Create");
    let created = Intent::CreatePlaylist { name: "Pluie".into(), description: String::new() };
    assert_eq!(stage.intents(), [created]);
}

fn the_editor_scrolls_when_the_keyboard_leaves_no_room(stage: &mut Stage) {
    stage.resize(844.0, 390.0, LogicalEdges::new(20.0, 20.0, 0.0, 0.0));
    stage.draw(new_playlist());
    stage.settle();
    stage.tap_at(stage.field("Name"));
    stage.open_keyboard(200.0);
    stage.settle();
    let name = stage.field("Name");
    assert!((20.0..190.0).contains(&name.y), "the name is written at {}", name.y);

    let end = LogicalPosition::new(name.x, name.y - 150.0);
    stage.swipe(name, end, Duration::from_millis(300));
    stage.settle();
    let (top, bottom) = stage.extent_of("Create");
    assert!(top > 20.0 && bottom <= 190.0, "the button goes from {top} to {bottom}");
}

/// The keyboard would otherwise push the top of a long sheet out of the screen.
fn a_sheet_closes_the_keyboard_behind_it(stage: &mut Stage) {
    stage.draw(ViewUpdate::Search(content::recent_searches()));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Search, ..shell() }));
    stage.settle();
    stage.tap_at(stage.field("Tracks, artists, albums, playlists"));
    stage.write("a");
    assert_eq!(stage.intents(), [Intent::QueryChanged("a".into())]);

    stage.draw(ViewUpdate::Sheet(Some(content::actions())));
    stage.settle();
    stage.write("b");
    assert_eq!(stage.intents(), [], "the field is not in use any more");
}

fn a_new_playlist_starts_blank(stage: &mut Stage) {
    let save = |name: &str| {
        stage.tap_at(stage.field("Name"));
        stage.write(name);
        stage.tap("Create");
        let intents = stage.intents();
        let [Intent::CreatePlaylist { name, .. }] = &intents[..] else { panic!("{intents:?}") };
        name.clone()
    };
    stage.draw(new_playlist());
    stage.settle();
    assert_eq!(save("Pluie"), "Pluie");

    stage.draw(ViewUpdate::Sheet(None));
    stage.settle();
    stage.draw(new_playlist());
    stage.settle();
    assert_eq!(save("Vent"), "Vent");

    // Opened again before it has finished to leave.
    stage.draw(ViewUpdate::Sheet(None));
    stage.wait(Duration::from_millis(100));
    stage.draw(new_playlist());
    stage.settle();
    assert_eq!(save("Sel"), "Sel");
}

fn a_recent_search_fills_the_field_in_use(stage: &mut Stage) {
    stage.draw(ViewUpdate::Search(content::recent_searches()));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Search, ..shell() }));
    stage.settle();
    stage.tap_at(stage.field("Tracks, artists, albums, playlists"));
    stage.tap("ondine");
    assert_eq!(stage.intents(), [Intent::RecentSearchTapped(0)]);

    let found = SearchView { query: "ondine".into(), ..content::search() };
    stage.draw(ViewUpdate::Search(found));
    stage.settle();
    assert!(stage.shows("Ligne d’eau, Ondine Varel"), "the results show");
    assert!(!stage.shows("Recent searches"));
    stage.tap_at(stage.field("Tracks, artists, albums, playlists"));
    stage.write("s");
    assert_eq!(stage.intents(), [Intent::QueryChanged("ondines".into())]);
}
