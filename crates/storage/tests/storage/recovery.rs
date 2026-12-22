//! A file that cannot be used is replaced; one that merely cannot be reached is kept.

use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};

use sillon_application::{
    ports::{LibraryCache, PageCache, PortError, StateStore},
    testing::sample::{track, tracks},
};
use sillon_storage::Database;

use crate::support::{Disk, PAGE_BUDGET};

fn assert_empty_and_usable(database: &Database) {
    assert_eq!(database.liked_tracks(), Ok(vec![]));
    assert_eq!(database.load("settings"), Ok(None));
    database.put_track(&track("a")).unwrap();
    assert_eq!(database.search("track", 10).unwrap().tracks, [track("a")]);
}

/// A file with enough tracks to span many pages.
fn filled() -> Disk {
    let disk = Disk::new();
    let db = disk.open();
    let listing: Vec<_> = (0..500).map(|i| track(&i.to_string())).collect();
    db.replace_liked_tracks(&listing).unwrap();
    db.save("settings", "dark").unwrap();
    disk
}

/// Opens a file whose header and schema are intact but whose content is overwritten.
fn open_damaged() -> (Disk, Database) {
    let disk = filled();
    let size = fs::metadata(&disk.path).unwrap().len();
    let intact = 3 * 4096;
    let mut file = fs::OpenOptions::new().write(true).open(&disk.path).unwrap();
    file.seek(SeekFrom::Start(intact)).unwrap();
    file.write_all(&vec![0xA5; (size - intact) as usize]).unwrap();
    let db = disk.open();
    assert_eq!(fs::metadata(&disk.path).unwrap().len(), size, "opening notices nothing");
    (disk, db)
}

#[test]
fn a_file_that_is_not_a_database_is_replaced() {
    for content in [&b"not a database, but long enough to look at"[..], &[0xFF; 10_000], b"?"] {
        let disk = Disk::new();
        fs::write(&disk.path, content).unwrap();
        assert_empty_and_usable(&disk.open());
        assert_eq!(disk.open().liked_tracks().unwrap(), [track("a")], "kept after a restart");
    }
}

#[test]
fn an_empty_file_is_a_new_database() {
    let disk = Disk::new();
    fs::write(&disk.path, b"").unwrap();
    assert_empty_and_usable(&disk.open());
}

#[test]
fn a_file_from_a_newer_version_is_replaced() {
    for version in [1_000, i32::MAX, -1] {
        let disk = filled();
        disk.raw().pragma_update(None, "user_version", version).unwrap();
        assert_empty_and_usable(&disk.open());
    }
}

#[test]
fn a_file_with_a_foreign_schema_is_replaced() {
    let disk = Disk::new();
    disk.raw().execute_batch("CREATE TABLE library_item (title)").unwrap();
    assert_empty_and_usable(&disk.open());
}

#[test]
fn damage_found_while_reading_is_repaired_on_the_spot() {
    let (disk, db) = open_damaged();
    assert_empty_and_usable(&db);
    drop(db);
    assert_eq!(disk.open().liked_tracks().unwrap(), [track("a")], "kept after a restart");
}

#[test]
fn damage_found_while_writing_is_repaired_on_the_spot() {
    let (_disk, db) = open_damaged();
    db.replace_liked_tracks(&tracks("b c")).unwrap();
    assert_eq!(db.liked_tracks().unwrap(), tracks("b c"));
}

#[test]
fn a_truncated_file_is_replaced() {
    let disk = filled();
    fs::OpenOptions::new().write(true).open(&disk.path).unwrap().set_len(5 * 4096).unwrap();
    assert_empty_and_usable(&disk.open());
}

#[test]
fn an_unreadable_item_does_not_hide_the_others() {
    let disk = Disk::new();
    let db = disk.open();
    db.replace_liked_tracks(&tracks("a b c")).unwrap();
    disk.raw()
        .execute("UPDATE library_item SET payload = '{' WHERE uri = 'spotify:track:b'", [])
        .unwrap();
    assert_eq!(db.liked_tracks().unwrap(), tracks("a c"));
    assert_eq!(db.search("track", 10).unwrap().tracks, tracks("a c"));
    db.replace_liked_tracks(&tracks("a b c")).unwrap();
    assert_eq!(db.liked_tracks().unwrap(), tracks("a b c"));
}

#[test]
fn missing_directories_are_created() {
    let disk = Disk::new();
    let path = disk.path.with_file_name("data").join("cache").join("sillon.db");
    assert_empty_and_usable(&Database::open(&path, PAGE_BUDGET).unwrap());
}

#[test]
fn a_place_that_cannot_hold_a_file_is_an_error() {
    let disk = Disk::new();
    fs::create_dir(&disk.path).unwrap();
    let result = Database::open(&disk.path, PAGE_BUDGET);
    assert!(matches!(result, Err(PortError::Storage(_))));
    assert!(disk.path.is_dir(), "nothing was deleted");
}

#[test]
fn the_log_is_merged_into_the_file_when_closing() {
    let disk = filled();
    assert_eq!(fs::read_dir(disk.path.parent().unwrap()).unwrap().count(), 1);
    assert!(disk.open().get("page", 0).unwrap().is_none());
}
