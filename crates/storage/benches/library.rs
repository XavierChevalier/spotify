//! What the user waits for, on a real file and a library of 10 000 liked tracks.

// Neither a test nor production code: a failure here should stop everything.
#![allow(clippy::unwrap_used)]

use std::{hint::black_box, path::Path, time::Duration};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use sillon_application::{ports::LibraryCache, testing::sample};
use sillon_domain::{AlbumRef, ArtistRef, Artwork, ArtworkVariant, Track};
use sillon_storage::Database;

const TRACKS: usize = 10_000;
const PAGE_BUDGET: u64 = 1_000_000;

const WORDS: [&str; 64] = [
    "a", "after", "all", "amber", "and", "another", "autumn", "away", "back", "blue", "bright",
    "broken", "burning", "city", "cold", "dance", "dawn", "day", "dream", "echo", "empty", "every",
    "falling", "fire", "garden", "ghost", "glass", "gold", "harbor", "heart", "home", "in",
    "island", "it", "last", "light", "little", "love", "midnight", "moon", "my", "never", "night",
    "of", "on", "paper", "quiet", "rain", "red", "river", "road", "running", "sea", "shadow",
    "silver", "sky", "slow", "stone", "summer", "the", "tide", "to", "winter", "you",
];

/// Repeatable pseudo-random numbers (splitmix64).
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (mixed ^ (mixed >> 31)) as usize % limit
    }

    fn words(&mut self, at_most: usize) -> String {
        let count = 1 + self.below(at_most);
        (0..count).map(|_| WORDS[self.below(WORDS.len())]).collect::<Vec<_>>().join(" ")
    }
}

/// Tracks as heavy as real ones: 22-character identifiers and three artwork addresses.
/// `edition` changes the content of every one of them, not its identity.
fn library(edition: &str) -> Vec<Track> {
    let mut dice = Dice(1);
    (0..TRACKS)
        .map(|i| {
            let album = i / 4;
            let artist = album / 3;
            let mut artist_names = Dice(artist as u64);
            Track {
                title: format!("{} {edition}", dice.words(4)).into(),
                artists: vec![ArtistRef {
                    id: format!("artist{artist:016}").as_str().into(),
                    name: artist_names.words(2).into(),
                }],
                album: AlbumRef {
                    id: format!("album{album:017}").as_str().into(),
                    title: Dice(album as u64).words(3).into(),
                    artwork: Artwork::new([640, 300, 64].map(|width| ArtworkVariant {
                        url: format!("https://img.test/image/{width:08}{album:032}").into(),
                        width: Some(width),
                    })),
                },
                ..sample::track(&format!("track{i:017}"))
            }
        })
        .collect()
}

fn open(directory: &Path) -> Database {
    Database::open(&directory.join("sillon.db"), PAGE_BUDGET).unwrap()
}

fn reads(criterion: &mut Criterion) {
    let directory = tempfile::tempdir().unwrap();
    let database = open(directory.path());
    database.replace_liked_tracks(&library("")).unwrap();
    let uris: Vec<_> = library("").iter().step_by(100).map(Track::uri).collect();

    criterion.bench_function("load 10 000 liked tracks", |bencher| {
        bencher.iter(|| database.liked_tracks().unwrap());
    });
    for query in ["a", "blue ri"] {
        criterion.bench_function(&format!("search \"{query}\" in 10 000 tracks"), |bencher| {
            bencher.iter(|| database.search(black_box(query), 20).unwrap());
        });
    }
    criterion.bench_function("contains 100 tracks", |bencher| {
        bencher.iter(|| database.contains(black_box(&uris)).unwrap());
    });
}

fn writes(criterion: &mut Criterion) {
    let (old, new) = (library(""), library("remastered"));
    let mut group = criterion.benchmark_group("replace 10 000 liked tracks");
    group.sample_size(20).measurement_time(Duration::from_secs(10));

    group.bench_function("first sync", |bencher| {
        bencher.iter_batched(
            || {
                let directory = tempfile::tempdir().unwrap();
                (open(directory.path()), directory)
            },
            |(database, directory)| {
                database.replace_liked_tracks(&old).unwrap();
                (database, directory)
            },
            BatchSize::PerIteration,
        );
    });

    let directory = tempfile::tempdir().unwrap();
    let database = open(directory.path());
    let mut editions = [&old, &new].into_iter().cycle();
    group.bench_function("everything changed", |bencher| {
        bencher.iter(|| database.replace_liked_tracks(editions.next().unwrap()).unwrap());
    });

    database.replace_liked_tracks(&old).unwrap();
    let mut starts = [0, 1].into_iter().cycle();
    group.bench_function("one added or removed", |bencher| {
        bencher.iter(|| database.replace_liked_tracks(&old[starts.next().unwrap()..]).unwrap());
    });
}

criterion_group!(benches, reads, writes);
criterion_main!(benches);
