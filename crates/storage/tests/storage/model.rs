//! The store compared with the simplest thing that could work: vectors.

use proptest::{collection::vec, prelude::*, sample::select};
use sillon_application::{
    ports::{LibraryCache, PageCache},
    testing::sample::{album, track},
};
use sillon_domain::{Album, AlbumRef, MatchQuality, Track, match_quality, normalize};
use sillon_storage::Database;

use crate::support::{Disk, PAGE_BUDGET};

#[derive(Clone, Debug)]
enum Change {
    ReplaceTracks(Vec<Track>),
    ReplaceAlbums(Vec<Album>),
    PutTrack(Track),
    PutAlbum(Album),
    RemoveTrack(Track),
    RemoveAlbum(Album),
    Clear,
    Restart,
}

/// Few words, sharing prefixes, so that searches find something.
fn name() -> impl Strategy<Value = String> {
    vec(select(&["Blue", "Bluebird", "Été", "Et", "River", "Rivers", "of"][..]), 1..4)
        .prop_map(|words| words.join(" "))
}

/// Few identifiers, so that the same item comes back.
fn id() -> impl Strategy<Value = String> {
    "[a-f]"
}

fn any_track() -> impl Strategy<Value = Track> {
    (id(), name(), name(), name()).prop_map(|(id, title, artist, record)| {
        let mut track = track(&id);
        track.title = title.into();
        track.artists[0].name = artist.into();
        track.album = AlbumRef { title: record.into(), ..track.album };
        track
    })
}

fn any_album() -> impl Strategy<Value = Album> {
    (id(), name()).prop_map(|(id, title)| Album { title: title.into(), ..album(&id) })
}

fn any_change() -> impl Strategy<Value = Change> {
    prop_oneof![
        3 => vec(any_track(), 0..8).prop_map(Change::ReplaceTracks),
        1 => vec(any_album(), 0..8).prop_map(Change::ReplaceAlbums),
        3 => any_track().prop_map(Change::PutTrack),
        1 => any_album().prop_map(Change::PutAlbum),
        2 => any_track().prop_map(Change::RemoveTrack),
        1 => any_album().prop_map(Change::RemoveAlbum),
        1 => Just(Change::Clear),
        1 => Just(Change::Restart),
    ]
}

/// Moves or inserts at the top.
fn put<T: Clone>(items: &mut Vec<T>, item: &T, same: impl Fn(&T) -> bool) {
    items.retain(|other| !same(other));
    items.insert(0, item.clone());
}

#[derive(Default)]
struct Model {
    tracks: Vec<Track>,
    albums: Vec<Album>,
}

impl Model {
    fn apply(&mut self, change: &Change) {
        match change {
            Change::ReplaceTracks(tracks) => {
                self.tracks.clear();
                for track in tracks.iter().rev() {
                    put(&mut self.tracks, track, |other| other.id == track.id);
                }
            }
            Change::ReplaceAlbums(albums) => {
                self.albums.clear();
                for album in albums.iter().rev() {
                    put(&mut self.albums, album, |other| other.id == album.id);
                }
            }
            Change::PutTrack(track) => put(&mut self.tracks, track, |other| other.id == track.id),
            Change::PutAlbum(album) => put(&mut self.albums, album, |other| other.id == album.id),
            Change::RemoveTrack(track) => self.tracks.retain(|other| other.id != track.id),
            Change::RemoveAlbum(album) => self.albums.retain(|other| other.id != album.id),
            Change::Clear => *self = Self::default(),
            Change::Restart => {}
        }
    }

    fn search(&self, query: &str, limit: usize) -> Vec<Track> {
        let query = normalize(query);
        let quality = |track: &Track| {
            let artists = track.artists.iter().map(|artist| normalize(&artist.name));
            let names: Vec<_> =
                artists.chain([normalize(&track.title), normalize(&track.album.title)]).collect();
            let in_one = names.iter().filter_map(|name| match_quality(&query, name)).max();
            let everywhere = query
                .split(' ')
                .all(|word| names.iter().any(|name| match_quality(word, name).is_some()));
            in_one.or(everywhere.then_some(MatchQuality::Words))
        };
        let mut found: Vec<_> =
            self.tracks.iter().filter_map(|track| Some((quality(track)?, track))).collect();
        // Stable: the listing is already sorted by recency.
        found.sort_by_key(|(quality, _)| std::cmp::Reverse(*quality));
        found.into_iter().take(limit).map(|(_, track)| track.clone()).collect()
    }
}

fn apply(database: &Database, change: &Change) {
    match change {
        Change::ReplaceTracks(tracks) => database.replace_liked_tracks(tracks),
        Change::ReplaceAlbums(albums) => database.replace_albums(albums),
        Change::PutTrack(track) => database.put_track(track),
        Change::PutAlbum(album) => database.put_album(album),
        Change::RemoveTrack(track) => database.remove(&track.uri()),
        Change::RemoveAlbum(album) => database.remove(&album.uri()),
        Change::Clear => LibraryCache::clear(database),
        Change::Restart => Ok(()),
    }
    .unwrap();
}

/// Text that stresses the query syntax more than random characters do.
fn hostile_text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[a-c\"'*^(){}:+,;%_\\\\ -]{0,30}",
        vec(select(&["AND", "OR", "NOT", "NEAR(", "\"", "*", "names:", "--", "\0", "a"][..]), 0..8)
            .prop_map(|words| words.join(" ")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    #[test]
    fn the_library_behaves_like_lists_in_memory(
        changes in vec(any_change(), 1..12),
        query in prop_oneof![name(), "[a-z]{1,2}( [a-z]{1,2})?"],
        limit in 0usize..5,
    ) {
        let disk = Disk::new();
        let mut database = disk.open();
        let mut model = Model::default();
        for change in &changes {
            if matches!(change, Change::Restart) {
                drop(database);
                database = disk.open();
            }
            apply(&database, change);
            model.apply(change);
            prop_assert_eq!(&database.liked_tracks().unwrap(), &model.tracks);
            prop_assert_eq!(&database.albums().unwrap(), &model.albums);
        }
        prop_assert_eq!(database.search(&query, limit).unwrap().tracks, model.search(&query, limit));
        let uris: Vec<_> = ["a", "b", "c", "d", "e", "f"].map(|id| track(id).uri()).into();
        let expected: Vec<_> =
            uris.iter().map(|uri| model.tracks.iter().any(|track| track.uri() == *uri)).collect();
        prop_assert_eq!(database.contains(&uris).unwrap(), expected);
        // A leftover in the index is invisible, but it would grow with every sync.
        let indexed = disk
            .raw()
            .query_row("SELECT count(*) FROM library_search_docsize", [], |row| row.get::<_, u32>(0));
        prop_assert_eq!(indexed, Ok((model.tracks.len() + model.albums.len()) as u32));
    }
}

proptest! {
    #[test]
    fn any_text_is_a_valid_query_that_finds_what_it_names(text in hostile_text(), cut in 0usize..40) {
        let database = Database::in_memory(PAGE_BUDGET).unwrap();
        let named = Album { title: text.as_str().into(), artists: vec![], ..album("named") };
        database.put_album(&named).unwrap();
        for query in [text.clone(), text.chars().take(cut).collect()] {
            let found = database.search(&query, 1).unwrap().albums;
            let expected = match_quality(&normalize(&query), &normalize(&text)).is_some();
            prop_assert_eq!(found == [named.clone()], expected, "{:?} in {:?}", query, text);
        }
    }

    #[test]
    fn the_page_cache_behaves_like_a_bounded_list(
        // A length writes a page, none reads it.
        operations in vec(("[a-f]", proptest::option::of(0usize..40)), 0..40),
    ) {
        const BUDGET: usize = 60;
        let database = Database::in_memory(BUDGET as u64).unwrap();
        // Most recently used first.
        let mut model: Vec<(String, String)> = Vec::new();
        for (time, (key, length)) in (0..).zip(operations) {
            let known = model.iter().position(|(other, _)| *other == key).map(|at| model.remove(at));
            if let Some(length) = length {
                let value = time.to_string().repeat(length);
                database.put(&key, &value, time).unwrap();
                if key.len() + value.len() <= BUDGET {
                    model.insert(0, (key, value));
                }
                let mut total = 0;
                model.retain(|(key, value)| {
                    total += key.len() + value.len();
                    total <= BUDGET
                });
            } else {
                let found = database.get(&key, time).unwrap().map(|(value, _)| value);
                prop_assert_eq!(found.as_ref(), known.as_ref().map(|(_, value)| value));
                model.splice(0..0, known);
            }
        }
    }
}
