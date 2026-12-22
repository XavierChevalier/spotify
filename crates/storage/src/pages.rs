use std::mem;

use parking_lot::Mutex;
use rusqlite::{OptionalExtension, Transaction, params};
use sillon_application::ports::{PageCache, PortResult};

use crate::Database;

/// What the page cache keeps in memory.
#[derive(Debug)]
pub struct PageUsage {
    budget: u64,
    /// Pages read since the last [`PageCache::put`], each once, the latest at the end. Recording each read in
    /// the file would make it wait for the writer; only evictions need to know, and only `put`
    /// evicts.
    reads: Mutex<Vec<String>>,
}

impl PageUsage {
    pub const fn new(budget: u64) -> Self {
        Self { budget, reads: Mutex::new(Vec::new()) }
    }

    fn record(&self, key: &str) {
        let mut reads = self.reads.lock();
        reads.retain(|other| other != key);
        reads.push(key.to_owned());
    }
}

impl PageCache for Database {
    fn get(&self, key: &str, now_ms: u64) -> PortResult<Option<(String, u64)>> {
        let page = self.store.read(|transaction| {
            transaction
                .prepare_cached("SELECT value, stored_ms FROM page WHERE key = ?1")?
                .query_row([key], |row| Ok((row.get(0)?, row.get::<_, i64>(1)?)))
                .optional()
        })?;
        Ok(page.map(|(value, stored_ms)| {
            self.pages.record(key);
            (value, now_ms.saturating_sub(stored_ms.cast_unsigned()))
        }))
    }

    fn put(&self, key: &str, value: &str, now_ms: u64) -> PortResult<()> {
        let reads = mem::take(&mut *self.pages.reads.lock());
        let too_large = (key.len() + value.len()) as u64 > self.pages.budget;
        self.store.write(|transaction| {
            for read in &reads {
                transaction
                    .prepare_cached(
                        "UPDATE page SET last_use = (SELECT max(last_use) + 1 FROM page)
                         WHERE key = ?1",
                    )?
                    .execute([read])?;
            }
            if too_large {
                transaction.prepare_cached("DELETE FROM page WHERE key = ?1")?.execute([key])?;
                return Ok(());
            }
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO page (key, value, stored_ms, last_use)
                     VALUES (?1, ?2, ?3, (SELECT ifnull(max(last_use), 0) + 1 FROM page))",
                )?
                .execute(params![key, value, now_ms.cast_signed()])?;
            evict(transaction, self.pages.budget)
        })
    }

    fn clear(&self) -> PortResult<()> {
        self.store.write(|transaction| transaction.execute_batch("DELETE FROM page"))
    }
}

/// Keeps the most recently used pages that fit in the budget together.
fn evict(transaction: &Transaction<'_>, budget: u64) -> rusqlite::Result<()> {
    transaction
        .prepare_cached(
            "DELETE FROM page WHERE rowid IN (
                 SELECT rowid FROM (
                     SELECT rowid, sum(bytes) OVER (ORDER BY last_use DESC) AS total FROM page
                 ) WHERE total > ?1
             )",
        )?
        .execute([i64::try_from(budget).unwrap_or(i64::MAX)])?;
    Ok(())
}
