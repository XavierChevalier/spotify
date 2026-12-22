//! From the start of the core to the library of the user on screen, without network: a file with
//! 10 000 liked tracks, real threads, everything but the window.
#![allow(clippy::unwrap_used)]

use std::{path::Path, sync::Arc, time::Duration};

use criterion::{Criterion, criterion_group, criterion_main};
use parking_lot::{Condvar, Mutex};
use sillon_application::{
    ports::LibraryCache,
    testing::{FakeBrowser, FakeMediaSession, FakePlayerApp, MemorySecrets, sample},
};
use sillon_audio::output::MemoryOutput;
use sillon_domain::Track;
use sillon_presentation::{LibraryItem, View, ViewUpdate};
use sillon_runtime::{Core, Endpoints, Platform, mailbox};
use sillon_storage::Database;

const TRACKS: u32 = 10_000;

#[derive(Default)]
struct Display {
    ready: Mutex<bool>,
    changed: Condvar,
}

impl View for Display {
    fn update(&self, update: ViewUpdate) {
        if let ViewUpdate::Library(view) = update
            && view.items.contains(&LibraryItem::LikedTracks { count: TRACKS })
        {
            *self.ready.lock() = true;
            self.changed.notify_all();
        }
    }
}

fn start(directory: &Path) {
    let platform = Platform {
        files: directory.join("files"),
        cache: directory.join("cache"),
        secrets: Arc::new(MemorySecrets::default()),
        browser: Arc::new(FakeBrowser::default()),
        player_app: Arc::new(FakePlayerApp::missing()),
        media_session: Box::new(|_| Arc::new(FakeMediaSession::default())),
        output: Box::new(MemoryOutput::new(48_000)),
        utc_offset_seconds: Arc::new(|| 0),
    };
    // Nobody answers there: the start must not wait for the network.
    let nowhere = "http://127.0.0.1:9".to_owned();
    let endpoints = Endpoints { api: nowhere.clone(), accounts: nowhere };
    let (_mailbox, inbox) = mailbox();
    let display = Arc::new(Display::default());
    let _running = Core::open(platform, endpoints).unwrap().launch(inbox, display.clone()).unwrap();
    let mut ready = display.ready.lock();
    while !*ready {
        let late = display.changed.wait_for(&mut ready, Duration::from_secs(20)).timed_out();
        assert!(!late, "the library never showed");
    }
}

fn startup(criterion: &mut Criterion) {
    let directory = tempfile::tempdir().unwrap();
    let tracks: Vec<Track> = (0..TRACKS).map(|index| sample::track(&index.to_string())).collect();
    let database = Database::open(&directory.path().join("files/sillon.db"), 1_000_000).unwrap();
    database.replace_liked_tracks(&tracks).unwrap();
    drop(database);
    criterion.bench_function("start with 10 000 liked tracks", |bencher| {
        bencher.iter(|| start(directory.path()));
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default().measurement_time(Duration::from_secs(6)).sample_size(20);
    targets = startup
}
criterion_main!(benches);
