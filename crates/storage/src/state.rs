use rusqlite::OptionalExtension;
use sillon_application::ports::{PortResult, StateStore};

use crate::Database;

impl StateStore for Database {
    fn load(&self, key: &str) -> PortResult<Option<String>> {
        self.store.read(|transaction| {
            transaction
                .prepare_cached("SELECT value FROM state WHERE key = ?1")?
                .query_row([key], |row| row.get(0))
                .optional()
        })
    }

    fn save(&self, key: &str, value: &str) -> PortResult<()> {
        self.store.write(|transaction| {
            transaction
                .prepare_cached("INSERT OR REPLACE INTO state (key, value) VALUES (?1, ?2)")?
                .execute([key, value])?;
            Ok(())
        })
    }

    fn delete(&self, key: &str) -> PortResult<()> {
        self.store.write(|transaction| {
            transaction.prepare_cached("DELETE FROM state WHERE key = ?1")?.execute([key])?;
            Ok(())
        })
    }
}
