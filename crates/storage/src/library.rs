use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Serialize, de::DeserializeOwned};
use sillon_application::ports::{LibraryCache, PortResult, SearchResults};
use sillon_domain::{
    Album, Artist, ArtistRef, MatchQuality, MediaUri, Playlist, Track, match_quality, normalize,
};

use crate::{Database, store::failure};

/// Words of a query looked up in the index. The candidates are then compared with the whole query:
/// more words would find the same items, at a cost that explodes when a long text is pasted.
const INDEXED_WORDS: usize = 16;

/// An entity the library lists. The four listings only differ by this.
trait Item: Serialize + DeserializeOwned {
    /// Value of the `kind` column. Stored: never change it.
    const KIND: i64;

    fn uri(&self) -> MediaUri;

    /// The names people look for it by.
    fn names(&self) -> Vec<&str>;
}

impl Item for Track {
    const KIND: i64 = 0;

    fn uri(&self) -> MediaUri {
        self.uri()
    }

    fn names(&self) -> Vec<&str> {
        let mut names = vec![&*self.title, &*self.album.title];
        names.extend(artist_names(&self.artists));
        names
    }
}

impl Item for Album {
    const KIND: i64 = 1;

    fn uri(&self) -> MediaUri {
        self.uri()
    }

    fn names(&self) -> Vec<&str> {
        let mut names = vec![&*self.title];
        names.extend(artist_names(&self.artists));
        names
    }
}

impl Item for Artist {
    const KIND: i64 = 2;

    fn uri(&self) -> MediaUri {
        self.uri()
    }

    fn names(&self) -> Vec<&str> {
        vec![&self.name]
    }
}

impl Item for Playlist {
    const KIND: i64 = 3;

    fn uri(&self) -> MediaUri {
        self.uri()
    }

    fn names(&self) -> Vec<&str> {
        vec![&self.name]
    }
}

fn artist_names(artists: &[ArtistRef]) -> impl Iterator<Item = &str> {
    artists.iter().map(|artist| &*artist.name)
}

/// What is stored of an item.
struct Row {
    uri: String,
    names: String,
    payload: String,
}

impl Row {
    fn new(item: &impl Item) -> PortResult<Self> {
        let names: Vec<_> = item.names().into_iter().map(normalize).collect();
        Ok(Self { uri: item.uri().to_string(), names: names.join("\n"), payload: to_json(item)? })
    }

    fn insert(&self, transaction: &Transaction<'_>, kind: i64, rank: i64) -> rusqlite::Result<()> {
        transaction
            .prepare_cached(
                "INSERT INTO library_item (kind, rank, uri, names, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![kind, rank, self.uri, self.names, self.payload])?;
        transaction
            .prepare_cached("INSERT INTO library_search (rowid, names) VALUES (?1, ?2)")?
            .execute(params![transaction.last_insert_rowid(), self.names])?;
        Ok(())
    }
}

fn delete(transaction: &Transaction<'_>, uri: &str) -> rusqlite::Result<()> {
    let key: Option<i64> = transaction
        .prepare_cached("DELETE FROM library_item WHERE uri = ?1 RETURNING key")?
        .query_row([uri], |row| row.get(0))
        .optional()?;
    if let Some(key) = key {
        transaction
            .prepare_cached("DELETE FROM library_search WHERE rowid = ?1")?
            .execute([key])?;
    }
    Ok(())
}

/// Something the user may be looking for. Greater is better: the order of the fields matters.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Hit {
    quality: MatchQuality,
    rank: i64,
    kind: i64,
    key: i64,
}

impl Database {
    fn listing<T: Item>(&self) -> PortResult<Vec<T>> {
        self.store.read(|transaction| {
            transaction
                .prepare_cached(
                    "SELECT payload FROM library_item WHERE kind = ?1 ORDER BY rank DESC",
                )?
                .query_map([T::KIND], decode)?
                .filter_map(Result::transpose)
                .collect()
        })
    }

    /// Only writes what changed: most syncs find a few new items at the top of a long listing.
    fn replace<T: Item>(&self, items: &[T]) -> PortResult<()> {
        // Everything slow that can be done before holding the write lock is done here.
        let mut rows = items.iter().map(Row::new).collect::<PortResult<Vec<_>>>()?;
        let mut known = HashSet::with_capacity(rows.len());
        rows.retain(|row| known.insert(row.uri.clone()));

        self.store.write(|transaction| {
            let mut old: HashMap<String, (i64, String)> = transaction
                .prepare_cached("SELECT uri, rank, payload FROM library_item WHERE kind = ?1")?
                .query_map([T::KIND], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
                .collect::<rusqlite::Result<_>>()?;
            // From the bottom, so that a new item at the top moves nothing.
            let mut top = 0;
            let mut changed = Vec::new();
            for row in rows.iter().rev() {
                match old.get(&row.uri) {
                    Some((rank, payload)) if *rank > top && *payload == row.payload => {
                        top = *rank;
                        old.remove(&row.uri);
                    }
                    _ => {
                        top += 1;
                        changed.push((top, row));
                    }
                }
            }
            // FTS5 writes a new segment each time a deletion follows an insertion: never mix them.
            old.keys().try_for_each(|uri| delete(transaction, uri))?;
            changed.iter().try_for_each(|(rank, row)| row.insert(transaction, T::KIND, *rank))
        })
    }

    fn put_item<T: Item>(&self, item: &T) -> PortResult<()> {
        let row = Row::new(item)?;
        self.store.write(|transaction| {
            delete(transaction, &row.uri)?;
            let top: i64 = transaction
                .prepare_cached("SELECT ifnull(max(rank), 0) FROM library_item WHERE kind = ?1")?
                .query_row([T::KIND], |row| row.get(0))?;
            row.insert(transaction, T::KIND, top + 1)
        })
    }
}

impl LibraryCache for Database {
    fn liked_tracks(&self) -> PortResult<Vec<Track>> {
        self.listing()
    }

    fn albums(&self) -> PortResult<Vec<Album>> {
        self.listing()
    }

    fn artists(&self) -> PortResult<Vec<Artist>> {
        self.listing()
    }

    fn playlists(&self) -> PortResult<Vec<Playlist>> {
        self.listing()
    }

    fn replace_liked_tracks(&self, tracks: &[Track]) -> PortResult<()> {
        self.replace(tracks)
    }

    fn replace_albums(&self, albums: &[Album]) -> PortResult<()> {
        self.replace(albums)
    }

    fn replace_artists(&self, artists: &[Artist]) -> PortResult<()> {
        self.replace(artists)
    }

    fn replace_playlists(&self, playlists: &[Playlist]) -> PortResult<()> {
        self.replace(playlists)
    }

    fn put_track(&self, track: &Track) -> PortResult<()> {
        self.put_item(track)
    }

    fn put_album(&self, album: &Album) -> PortResult<()> {
        self.put_item(album)
    }

    fn put_artist(&self, artist: &Artist) -> PortResult<()> {
        self.put_item(artist)
    }

    fn put_playlist(&self, playlist: &Playlist) -> PortResult<()> {
        self.put_item(playlist)
    }

    fn remove(&self, uri: &MediaUri) -> PortResult<()> {
        self.store.write(|transaction| delete(transaction, &uri.to_string()))
    }

    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>> {
        let uris = to_json(&uris)?;
        self.store.read(|transaction| {
            transaction
                .prepare_cached(
                    "SELECT value IN (SELECT uri FROM library_item) FROM json_each(?1)
                     ORDER BY json_each.key",
                )?
                .query_map([&uris], |row| row.get(0))?
                .collect()
        })
    }

    fn search(&self, query: &str, limit: usize) -> PortResult<SearchResults> {
        let query = normalize(query);
        if query.is_empty() {
            return Ok(SearchResults::default());
        }
        let expression = prefix_expression(&query);
        self.store.read(|transaction| {
            let mut hits = transaction
                .prepare_cached(
                    "SELECT item.names, item.rank, item.kind, item.key
                     FROM library_search JOIN library_item AS item
                       ON item.key = library_search.rowid
                     WHERE library_search MATCH ?1",
                )?
                .query_map([&expression], |row| {
                    let Some(quality) = best_quality(&query, row.get_ref(0)?.as_str()?) else {
                        return Ok(None);
                    };
                    Ok(Some(Hit {
                        quality,
                        rank: row.get(1)?,
                        kind: row.get(2)?,
                        key: row.get(3)?,
                    }))
                })?
                .filter_map(Result::transpose)
                .collect::<rusqlite::Result<Vec<_>>>()?;
            hits.sort_unstable_by(|a, b| b.cmp(a));
            Ok(SearchResults {
                tracks: load_best(transaction, &hits, limit)?,
                artists: load_best(transaction, &hits, limit)?,
                albums: load_best(transaction, &hits, limit)?,
                playlists: load_best(transaction, &hits, limit)?,
            })
        })
    }

    fn clear(&self) -> PortResult<()> {
        self.store.write(|transaction| {
            transaction.execute_batch(
                "DELETE FROM library_item;
                 INSERT INTO library_search (library_search) VALUES ('delete-all');",
            )
        })
    }
}

/// FTS5 expression for "every word of `query` starts some word". Quoted words are never
/// operators, and normalized ones cannot contain a quote.
fn prefix_expression(query: &str) -> String {
    let words = query.split(' ').take(INDEXED_WORDS).map(|word| format!("\"{word}\"*"));
    words.collect::<Vec<_>>().join(" ")
}

/// `None` when a word of the query is missing.
fn best_quality(query: &str, names: &str) -> Option<MatchQuality> {
    let in_one_name = names.split('\n').filter_map(|name| match_quality(query, name)).max();
    // The words can also be spread over several names: title and artist, typically.
    in_one_name
        .or_else(|| match_quality(query, &names.replace('\n', " ")).map(|_| MatchQuality::Words))
}

fn load_best<T: Item>(
    transaction: &Transaction<'_>,
    hits: &[Hit],
    limit: usize,
) -> rusqlite::Result<Vec<T>> {
    let mut payload =
        transaction.prepare_cached("SELECT payload FROM library_item WHERE key = ?1")?;
    hits.iter()
        .filter(|hit| hit.kind == T::KIND)
        .take(limit)
        .filter_map(|hit| payload.query_row([hit.key], decode).transpose())
        .collect()
}

/// Reads the payload in the first column. One that cannot be read is left out rather than making
/// its whole listing unavailable; the next sync writes it again.
fn decode<T: Item>(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<T>> {
    let item = serde_json::from_slice(row.get_ref(0)?.as_bytes()?);
    Ok(item.inspect_err(|error| log::warn!("unreadable library item left out: {error}")).ok())
}

fn to_json(value: &impl Serialize) -> PortResult<String> {
    serde_json::to_string(value).map_err(|error| failure(&error))
}
