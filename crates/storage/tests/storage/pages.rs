use sillon_application::ports::PageCache;
use sillon_storage::Database;

use crate::support::{Disk, everywhere};

fn value(database: &Database, key: &str) -> Option<String> {
    database.get(key, 0).unwrap().map(|(value, _)| value)
}

/// The keys still there. Reads count as uses, so always in the same order.
fn kept(database: &Database, keys: &str) -> String {
    keys.split(' ').filter(|key| value(database, key).is_some()).collect::<Vec<_>>().join(" ")
}

/// Runs with a budget of three entries of [`put`].
fn with_room_for_three(behavior: impl Fn(&Database)) {
    let disk = Disk::new();
    behavior(&Database::open(&disk.path, 30).unwrap());
    behavior(&Database::in_memory(30).unwrap());
}

/// An entry of ten bytes, key included.
fn put(database: &Database, key: &str) {
    database.put(key, &"x".repeat(10 - key.len()), 0).unwrap();
}

#[test]
fn a_page_comes_back_with_its_age() {
    everywhere(|db| {
        db.put("album/a", "{\"titre\":\"été\"}", 1_000).unwrap();
        assert_eq!(db.get("album/a", 1_250), Ok(Some(("{\"titre\":\"été\"}".into(), 250))));
        assert_eq!(db.get("album/b", 1_250), Ok(None));
    });
}

#[test]
fn a_page_is_never_older_than_zero_when_the_clock_goes_back() {
    everywhere(|db| {
        db.put("a", "1", 1_000).unwrap();
        assert_eq!(db.get("a", 10), Ok(Some(("1".into(), 0))));
        db.put("b", "2", u64::MAX).unwrap();
        assert_eq!(db.get("b", u64::MAX), Ok(Some(("2".into(), 0))));
    });
}

#[test]
fn putting_a_page_again_replaces_its_value_and_age() {
    everywhere(|db| {
        db.put("a", "old", 1_000).unwrap();
        db.put("a", "new", 2_000).unwrap();
        assert_eq!(db.get("a", 2_005), Ok(Some(("new".into(), 5))));
    });
}

#[test]
fn the_oldest_pages_leave_when_the_budget_is_exceeded() {
    with_room_for_three(|db| {
        for key in ["a", "b", "c", "d"] {
            put(db, key);
        }
        assert_eq!(kept(db, "a b c d"), "b c d");
    });
}

#[test]
fn a_page_read_or_written_recently_stays() {
    with_room_for_three(|db| {
        for key in ["a", "b", "c"] {
            put(db, key);
        }
        assert!(value(db, "a").is_some());
        put(db, "b");
        put(db, "d");
        put(db, "e");
        assert_eq!(kept(db, "a b c d e"), "b d e");
    });
}

#[test]
fn a_page_read_twice_counts_from_its_last_read() {
    with_room_for_three(|db| {
        for key in ["a", "b", "c"] {
            put(db, key);
        }
        for key in ["a", "b", "a"] {
            assert!(value(db, key).is_some());
        }
        put(db, "d");
        put(db, "e");
        assert_eq!(kept(db, "a b c d e"), "a d e");
    });
}

#[test]
fn the_budget_counts_bytes_not_pages_nor_characters() {
    with_room_for_three(|db| {
        put(db, "a");
        put(db, "b");
        // Nineteen bytes in ten characters: "b" no longer fits.
        db.put("c", &"é".repeat(9), 0).unwrap();
        assert_eq!(kept(db, "a b c"), "b c");
        db.put("d", &"é".repeat(10), 0).unwrap();
        assert_eq!(kept(db, "a b c d"), "d");
    });
}

#[test]
fn a_page_larger_than_the_budget_is_not_kept_and_evicts_nothing() {
    with_room_for_three(|db| {
        put(db, "a");
        put(db, "b");
        db.put("b", &"x".repeat(30), 0).unwrap();
        // The previous "b" is outdated: serving it would be wrong.
        assert_eq!(kept(db, "a b"), "a");
    });
}

#[test]
fn a_smaller_budget_applies_to_an_existing_file() {
    let disk = Disk::new();
    let db = disk.open();
    for key in ["a", "b", "c"] {
        put(&db, key);
    }
    drop(db);
    let db = Database::open(&disk.path, 20).unwrap();
    put(&db, "d");
    assert_eq!(kept(&db, "a b c d"), "c d");
}

#[test]
fn clear_empties_the_cache() {
    everywhere(|db| {
        put(db, "a");
        PageCache::clear(db).unwrap();
        assert_eq!(value(db, "a"), None);
    });
}
