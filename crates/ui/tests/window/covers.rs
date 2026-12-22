//! When covers are asked for, and what happens to those that do not come.

use std::time::Duration;

use sillon_presentation::{Route, ShellView, Tab, ViewUpdate};

use crate::{content, looks::shell, stage::Stage};

type Test = fn(&mut Stage);

pub const ALL: &[(&str, Test)] = &[
    ("a_long_discography_is_loaded_once", a_long_discography_is_loaded_once),
    ("only_visible_covers_are_asked_for", only_visible_covers_are_asked_for),
    ("covers_come_with_the_network", covers_come_with_the_network),
    ("a_cover_that_failed_is_asked_for_again", a_cover_that_failed_is_asked_for_again),
    (
        "a_cover_that_is_gone_for_good_does_not_hold_up_the_others",
        a_cover_that_is_gone_for_good_does_not_hold_up_the_others,
    ),
];

/// The page of an artist with 200 records, over a home page.
fn discography(stage: &Stage) {
    stage.draw(ViewUpdate::Home(content::home()));
    stage.draw(ViewUpdate::Artist(content::prolific_artist()));
    let page = Some(Route::Artist("ondine".into()));
    stage.draw(ViewUpdate::Shell(ShellView { page, depth: 1, ..shell() }));
    stage.settle();
}

fn a_long_discography_is_loaded_once(stage: &mut Stage) {
    discography(stage);
    stage.settle();
    stage.artwork().requests();
    stage.settle();
    assert_eq!(stage.artwork().requests().len(), 0, "the page is complete, nothing moves");
}

fn only_visible_covers_are_asked_for(stage: &mut Stage) {
    discography(stage);
    let asked = stage.artwork().requested();
    let count = asked.iter().filter(|url| url.contains("full size")).count();
    assert!((3..10).contains(&count), "{count} records for a shelf that shows three");
}

fn covers_come_with_the_network(stage: &mut Stage) {
    stage.artwork().set_reachable(false);
    stage.draw(ViewUpdate::Shell(ShellView { offline: true, ..shell() }));
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
    let missed = stage.artwork().requested();
    assert!(missed.contains("Salins"), "{missed:?}");

    // The home page has not changed: the core only announces the network.
    stage.artwork().set_reachable(true);
    stage.draw(ViewUpdate::Shell(shell()));
    stage.settle();
    assert_eq!(stage.artwork().requested(), missed);
}

fn a_cover_that_failed_is_asked_for_again(stage: &mut Stage) {
    stage.artwork().set_reachable(false);
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
    let missed = stage.artwork().requested();
    assert!(missed.contains("Salins"), "{missed:?}");
    stage.settle();
    assert_eq!(stage.artwork().requests().len(), 0, "not at once: the service may be in trouble");

    stage.artwork().set_reachable(true);
    stage.wait(Duration::from_mins(1));
    stage.settle();
    assert_eq!(stage.artwork().requested(), missed);
}

fn a_cover_that_is_gone_for_good_does_not_hold_up_the_others(stage: &mut Stage) {
    stage.artwork().lose(&["Salins"]);
    stage.draw(ViewUpdate::Home(content::home()));
    stage.settle();
    // Asked for less and less often: the next time is in four minutes.
    for seconds in [30, 60, 120] {
        stage.artwork().requests();
        stage.let_pass(Duration::from_secs(seconds));
        stage.settle();
        assert_eq!(stage.artwork().requests(), ["Salins"], "after {seconds} s");
    }

    // One cover of the next page is missed, the others come: the service answers.
    stage.artwork().lose(&["Salins", "Ligne d’eau"]);
    stage.draw(ViewUpdate::Search(content::search()));
    stage.draw(ViewUpdate::Shell(ShellView { tab: Tab::Search, ..shell() }));
    stage.settle();
    assert!(stage.artwork().requested().contains("Ligne d’eau"));
    stage.artwork().lose(&["Salins"]);
    stage.let_pass(Duration::from_secs(20));
    stage.settle();
    assert_eq!(stage.artwork().requests().len(), 0, "not at once");
    stage.let_pass(Duration::from_secs(20));
    stage.settle();
    assert!(stage.artwork().requested().contains("Ligne d’eau"), "it is still missing");

    // What never comes is still asked for less and less.
    for _ in 0..30 {
        stage.let_pass(Duration::from_secs(10));
    }
    stage.settle();
    let requests = stage.artwork().requests();
    assert!(requests.len() <= 4, "{requests:?}");
}
