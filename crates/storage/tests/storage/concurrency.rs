use std::{collections::BTreeSet, thread};

use sillon_application::{
    ports::{LibraryCache, PageCache, StateStore},
    testing::sample::{track, tracks},
};
use sillon_domain::Track;

use crate::support::{Disk, everywhere};

#[test]
fn readers_do_not_wait_for_a_write_in_progress() {
    let disk = Disk::new();
    let db = disk.open();
    db.replace_liked_tracks(&tracks("a b")).unwrap();
    db.put("page", "content", 0).unwrap();
    db.save("settings", "dark").unwrap();
    let raw = disk.raw();
    raw.execute_batch("BEGIN EXCLUSIVE; DELETE FROM library_item; DELETE FROM page").unwrap();
    assert_eq!(db.liked_tracks().unwrap(), tracks("a b"));
    assert_eq!(db.search("track", 10).unwrap().tracks.len(), 2);
    assert_eq!(db.contains(&[track("a").uri()]), Ok(vec![true]));
    assert_eq!(db.get("page", 0), Ok(Some(("content".into(), 0))));
    assert_eq!(db.load("settings"), Ok(Some("dark".into())));
    raw.execute_batch("COMMIT").unwrap();
    assert_eq!(db.liked_tracks().unwrap(), []);
}

#[test]
fn a_reader_sees_the_old_listing_or_the_new_one_never_a_mix() {
    everywhere(|db| {
        // Two listings of the same tracks, told apart by order and title.
        let listing = |version: &str| -> Vec<Track> {
            let mut tracks: Vec<_> = (0..300)
                .map(|i| Track { title: version.into(), ..track(&i.to_string()) })
                .collect();
            if version == "new" {
                tracks.reverse();
            }
            tracks
        };
        let versions = [listing("old"), listing("new")];
        db.replace_liked_tracks(&versions[0]).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                for version in versions.iter().cycle().skip(1).take(6) {
                    db.replace_liked_tracks(version).unwrap();
                }
            });
            // More readers than connections.
            for _ in 0..5 {
                scope.spawn(|| {
                    for _ in 0..5 {
                        assert!(versions.contains(&db.liked_tracks().unwrap()));
                        let found = db.search("artist", 300).unwrap().tracks;
                        let titles: BTreeSet<_> = found.iter().map(|track| &track.title).collect();
                        assert_eq!((found.len(), titles.len()), (300, 1));
                    }
                });
            }
        });
    });
}

#[test]
fn writers_take_turns() {
    everywhere(|db| {
        thread::scope(|scope| {
            for writer in 0..4 {
                scope.spawn(move || {
                    for i in 0..25 {
                        db.put_track(&track(&format!("{writer}x{i}"))).unwrap();
                    }
                });
            }
        });
        assert_eq!(db.liked_tracks().unwrap().len(), 100);
    });
}

#[test]
fn threads_that_meet_the_same_damage_all_recover() {
    let disk = Disk::new();
    drop(disk.open());
    let db = disk.open();
    // The schema now lies about where the data is, which every connection notices.
    let raw = disk.raw();
    raw.execute_batch(
        "PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET rootpage = 1000000 WHERE name = 'state'",
    )
    .unwrap();
    drop(raw);
    thread::scope(|scope| {
        for writer in 0..4 {
            let db = &db;
            scope.spawn(move || {
                let key = writer.to_string();
                db.save(&key, "kept").unwrap();
                assert_eq!(db.load(&key), Ok(Some("kept".into())));
            });
        }
    });
    for writer in 0..4 {
        assert_eq!(db.load(&writer.to_string()), Ok(Some("kept".into())));
    }
}
