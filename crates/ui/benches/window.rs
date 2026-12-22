//! What a frame costs, drawn by the processor alone. A phone gives most of this work to its
//! graphics chip: these figures are for comparing two versions, and an upper bound.
//!
//! At 120 images per second a frame has 8.3 ms, at 60 it has 16.7 ms.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../tests/window/content.rs"]
#[allow(dead_code)]
mod content;

use std::{hint::black_box, rc::Rc, sync::Arc, time::Duration};

use criterion::{Criterion, criterion_group, criterion_main};
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions, mock_elapsed_time};
use sillon_presentation::{
    CollectionView, LibraryItem, LibraryView, Route, ShellView, Tab, TrackRow, ViewUpdate,
};
use sillon_ui::{Dispatch, Ui};
use slint::{
    ComponentHandle, LogicalPosition, LogicalSize,
    platform::{PointerEventButton, WindowEvent},
};

const FRAME: Duration = Duration::from_millis(16);

fn open() -> Ui {
    let ignore: Dispatch = Rc::new(|_| {});
    let ui = Ui::new(&ignore, Arc::new(content::Covers::default()), "fr").unwrap();
    ui.window().window().set_size(LogicalSize::new(390.0, 844.0));
    ui.window().show().unwrap();
    ui.draw(ViewUpdate::Player(content::player()));
    ui.draw(ViewUpdate::Shell(shell()));
    ui
}

fn shell() -> ShellView {
    ShellView { signed_in: true, ..ShellView::default() }
}

fn frame(ui: &Ui) {
    mock_elapsed_time(FRAME);
    black_box(ui.window().window().take_snapshot().unwrap());
}

fn settle(ui: &Ui) {
    for _ in 0..60 {
        frame(ui);
    }
}

fn event(ui: &Ui, event: WindowEvent) {
    ui.window().window().dispatch_event(event);
}

/// The finger goes up and down without leaving the screen: every frame moves the list.
fn scroll(criterion: &mut Criterion, name: &str, ui: &Ui) {
    let at = |step: u32| {
        let turn = step % 60;
        let height = if turn < 30 { turn } else { 60 - turn };
        LogicalPosition::new(195.0, 620.0 - f32::from(u16::try_from(height).unwrap()) * 12.0)
    };
    event(ui, WindowEvent::PointerPressed { position: at(0), button: PointerEventButton::Left });
    let mut step = 0;
    criterion.bench_function(name, |bencher| {
        bencher.iter(|| {
            step += 1;
            event(ui, WindowEvent::PointerMoved { position: at(step) });
            frame(ui);
        });
    });
    event(ui, WindowEvent::PointerReleased { position: at(0), button: PointerEventButton::Left });
}

fn window(criterion: &mut Criterion) {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("skia".into()),
    })))
    .unwrap();

    criterion.bench_function("open the window and draw the home page", |bencher| {
        bencher.iter(|| {
            let ui = open();
            ui.draw(ViewUpdate::Home(content::home()));
            frame(&ui);
            ui.window().hide().unwrap();
        });
    });

    let ui = open();
    ui.draw(ViewUpdate::Home(content::home()));
    settle(&ui);
    criterion.bench_function("frame: home page at rest", |bencher| bencher.iter(|| frame(&ui)));

    let mut open_player = false;
    let mut left = 0;
    criterion.bench_function("frame: player opening and closing", |bencher| {
        bencher.iter(|| {
            if left == 0 {
                open_player = !open_player;
                ui.draw(ViewUpdate::Shell(ShellView { player_open: open_player, ..shell() }));
                left = 20;
            }
            left -= 1;
            frame(&ui);
        });
    });

    let some = content::library().items;
    let items: Vec<LibraryItem> = some.iter().cycle().take(5_000).cloned().collect();
    let library = LibraryView { items, ..LibraryView::default() };
    ui.draw(ViewUpdate::Shell(ShellView { tab: Tab::Library, ..shell() }));
    let mut syncing = false;
    criterion.bench_function("update: library of 5 000 entries", |bencher| {
        bencher.iter(|| {
            syncing = !syncing;
            ui.draw(ViewUpdate::Library(LibraryView { syncing, ..library.clone() }));
            frame(&ui);
        });
    });
    settle(&ui);
    scroll(criterion, "frame: scrolling 5 000 entries", &ui);

    let rows: Vec<TrackRow> = content::tracks().iter().cycle().take(10_000).cloned().collect();
    let page = CollectionView { tracks: rows.into(), ..content::collection() };
    ui.draw(ViewUpdate::Collection(page));
    let route = Some(Route::LikedTracks);
    ui.draw(ViewUpdate::Shell(ShellView { page: route, depth: 1, ..shell() }));
    settle(&ui);
    scroll(criterion, "frame: scrolling 10 000 tracks", &ui);
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4))
        .sample_size(30);
    targets = window
}
criterion_main!(benches);
