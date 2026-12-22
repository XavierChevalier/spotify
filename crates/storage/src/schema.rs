//! Versioned schema. `PRAGMA user_version` says which version a file is at.

use rusqlite::{Connection, TransactionBehavior};

/// `MIGRATIONS[n]` takes a file from version `n` to `n + 1`. Published entries never change.
const MIGRATIONS: &[&str] = &[
    include_str!("migrations/001_library.sql"),
    include_str!("migrations/002_pages.sql"),
    include_str!("migrations/003_state.sql"),
];

/// Brings a file to the latest version. `Ok(false)` when it was written by a newer Sillon.
///
/// Each step is a transaction: an interrupted migration resumes where it stopped.
pub fn migrate(connection: &mut Connection) -> rusqlite::Result<bool> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    // SQLite allows negative versions, Sillon never writes one: as foreign as a future version.
    let version = usize::try_from(version).unwrap_or(usize::MAX);
    for (sql, next) in MIGRATIONS.iter().zip(1_i64..).skip(version) {
        let step = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        step.execute_batch(sql)?;
        step.pragma_update(None, "user_version", next)?;
        step.commit()?;
    }
    Ok(version <= MIGRATIONS.len())
}

#[cfg(test)]
mod tests {
    use sillon_application::{
        ports::{LibraryCache, PageCache, StateStore},
        testing::sample::{album, artist, playlist, track},
    };

    use super::*;
    use crate::Database;

    /// Rows as version 1 wrote them. If a change of the domain makes this unreadable, do not
    /// update it: add a migration that empties the table.
    const VERSION_1_ROWS: &str = r#"
        INSERT INTO library_item (key, kind, rank, uri, names, payload) VALUES
        (1, 0, 1, 'spotify:track:a', 'track a
album a
artist a', '{"id":"a","title":"Track a","artists":[{"id":"artist-a","name":"Artist a"}],"album":{"id":"album-a","title":"Album a","artwork":[{"url":"https://img.test/a/640","width":640},{"url":"https://img.test/a/300","width":300},{"url":"https://img.test/a/64","width":64}]},"duration":{"secs":180,"nanos":0},"disc":1,"number":1,"explicit":false,"playable":true}'),
        (2, 1, 1, 'spotify:album:b', 'album b
ana', '{"id":"b","title":"Album b","artists":[{"id":"ana","name":"Ana"}],"artwork":[{"url":"https://img.test/b/640","width":640},{"url":"https://img.test/b/300","width":300},{"url":"https://img.test/b/64","width":64}],"kind":"Album","release_year":2020,"total_tracks":10}'),
        (3, 2, 1, 'spotify:artist:c', 'artist c', '{"id":"c","name":"Artist c","artwork":[{"url":"https://img.test/c/640","width":640},{"url":"https://img.test/c/300","width":300},{"url":"https://img.test/c/64","width":64}]}'),
        (4, 3, 1, 'spotify:playlist:d', 'playlist d', '{"id":"d","name":"Playlist d","description":"","owner":{"id":"me","name":"Me"},"artwork":[{"url":"https://img.test/d/640","width":640},{"url":"https://img.test/d/300","width":300},{"url":"https://img.test/d/64","width":64}],"total_tracks":0,"collaborative":false,"snapshot":"1"}');
        INSERT INTO library_search (rowid, names) SELECT key, names FROM library_item;
    "#;

    fn at_version(version: usize) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        for (sql, next) in MIGRATIONS[..version].iter().zip(1_i64..) {
            connection.execute_batch(sql).unwrap();
            connection.pragma_update(None, "user_version", next).unwrap();
        }
        connection
    }

    #[test]
    fn every_earlier_version_is_migrated_without_losing_its_content() {
        for version in 1..=MIGRATIONS.len() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("sillon.db");
            let old = at_version(version);
            old.execute_batch(VERSION_1_ROWS).unwrap();
            old.execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();

            let database = Database::open(&path, 100).unwrap();
            assert_eq!(database.liked_tracks().unwrap(), [track("a")], "from version {version}");
            assert_eq!(database.albums().unwrap(), [album("b")]);
            assert_eq!(database.artists().unwrap(), [artist("c")]);
            assert_eq!(database.playlists().unwrap(), [playlist("d")]);
            assert_eq!(database.search("track", 1).unwrap().tracks, [track("a")]);
            database.put("page", "content", 0).unwrap();
            assert_eq!(database.get("page", 0), Ok(Some(("content".into(), 0))));
            database.save("settings", "dark").unwrap();
            assert_eq!(database.load("settings"), Ok(Some("dark".into())));
        }
    }

    #[test]
    fn migrating_is_only_done_once() {
        let mut connection = at_version(0);
        assert_eq!(migrate(&mut connection), Ok(true));
        connection.execute_batch(VERSION_1_ROWS).unwrap();
        assert_eq!(migrate(&mut connection), Ok(true));
        let count = "SELECT count(*) FROM library_item";
        assert_eq!(connection.query_row(count, [], |row| row.get(0)), Ok(4));
    }

    #[test]
    fn a_failing_step_changes_nothing() {
        let mut connection = at_version(1);
        // Makes the second statement of the step fail, after its first one created `page`.
        connection.execute_batch("CREATE TABLE page_by_last_use (x)").unwrap();
        assert!(migrate(&mut connection).is_err());
        assert_eq!(
            connection.pragma_query_value(None, "user_version", |row| row.get(0)),
            Ok(1),
            "resumes from the last completed step"
        );
        assert!(!connection.table_exists(None, "page").unwrap());
    }
}
