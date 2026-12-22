use sillon_application::{
    ports::{LibraryCache, PageCache, StateStore},
    testing::sample::track,
};

use crate::support::{Disk, everywhere};

#[test]
fn a_value_is_kept_until_replaced_or_deleted() {
    everywhere(|db| {
        assert_eq!(db.load("queue"), Ok(None));
        db.save("queue", "one").unwrap();
        db.save("settings", "dark").unwrap();
        assert_eq!(db.load("queue"), Ok(Some("one".into())));
        db.save("queue", "two").unwrap();
        assert_eq!(db.load("queue"), Ok(Some("two".into())));
        db.delete("queue").unwrap();
        db.delete("queue").unwrap();
        assert_eq!(db.load("queue"), Ok(None));
        assert_eq!(db.load("settings"), Ok(Some("dark".into())));
    });
}

#[test]
fn everything_outlives_the_process() {
    let disk = Disk::new();
    let db = disk.open();
    db.save("settings", "dark").unwrap();
    db.put("page", "content", 0).unwrap();
    db.put_track(&track("a")).unwrap();
    drop(db);
    let db = disk.open();
    assert_eq!(db.load("settings"), Ok(Some("dark".into())));
    assert_eq!(db.get("page", 0), Ok(Some(("content".into(), 0))));
    assert_eq!(db.liked_tracks(), Ok(vec![track("a")]));
}

#[test]
fn clearing_the_library_or_the_pages_leaves_the_rest() {
    everywhere(|db| {
        db.save("settings", "dark").unwrap();
        db.put("page", "content", 0).unwrap();
        db.put_track(&track("a")).unwrap();
        LibraryCache::clear(db).unwrap();
        assert!(db.get("page", 0).unwrap().is_some());
        db.put_track(&track("a")).unwrap();
        PageCache::clear(db).unwrap();
        assert_eq!(db.liked_tracks().unwrap().len(), 1);
        assert_eq!(db.load("settings"), Ok(Some("dark".into())));
    });
}
