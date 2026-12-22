use std::sync::Arc;

use sillon_application::{
    ports::{LibraryCache, PortError, SearchResults},
    testing::{
        contract,
        sample::{album, artist, playlist, track, tracks},
    },
};
use sillon_domain::{Album, AlbumRef, ArtistRef, MediaUri, Track};
use sillon_storage::Database;

use crate::support::{Disk, everywhere};

fn liked(database: &Database) -> Vec<String> {
    ids(&database.liked_tracks().unwrap())
}

fn ids(tracks: &[Track]) -> Vec<String> {
    tracks.iter().map(|track| track.id.to_string()).collect()
}

fn song(id: &str, title: &str, artists: &[&str], album: &str) -> Track {
    Track {
        title: title.into(),
        artists: artists
            .iter()
            .map(|name| ArtistRef { id: id.into(), name: Arc::from(*name) })
            .collect(),
        album: AlbumRef { title: album.into(), ..track(id).album },
        ..track(id)
    }
}

fn found(database: &Database, query: &str) -> Vec<String> {
    ids(&database.search(query, 10).unwrap().tracks)
}

#[test]
fn listings_start_empty() {
    everywhere(|db| {
        assert_eq!(db.liked_tracks(), Ok(vec![]));
        assert_eq!(db.albums(), Ok(vec![]));
        assert_eq!(db.artists(), Ok(vec![]));
        assert_eq!(db.playlists(), Ok(vec![]));
    });
}

#[test]
fn listings_come_back_complete_and_in_the_order_they_were_written() {
    everywhere(|db| {
        let tracks = tracks("c a b");
        let albums = [album("z"), album("y")];
        let artists = [artist("n"), artist("m")];
        let playlists = [playlist("q"), playlist("p")];
        db.replace_liked_tracks(&tracks).unwrap();
        db.replace_albums(&albums).unwrap();
        db.replace_artists(&artists).unwrap();
        db.replace_playlists(&playlists).unwrap();
        assert_eq!(db.liked_tracks().unwrap(), tracks);
        assert_eq!(db.albums().unwrap(), albums);
        assert_eq!(db.artists().unwrap(), artists);
        assert_eq!(db.playlists().unwrap(), playlists);
    });
}

#[test]
fn replacing_a_listing_leaves_nothing_of_the_old_one() {
    everywhere(|db| {
        for (listing, expected) in
            [("a b c", "a b c"), ("d c a", "d c a"), ("a c d", "a c d"), ("c", "c"), ("", "")]
        {
            db.replace_liked_tracks(&tracks(listing)).unwrap();
            assert_eq!(liked(db).join(" "), expected);
        }
        assert!(db.search("track", 10).unwrap().is_empty());
    });
}

#[test]
fn replacing_updates_items_whose_details_changed() {
    everywhere(|db| {
        db.replace_liked_tracks(&[song("a", "Old Name", &[], ""), track("b")]).unwrap();
        let renamed = song("a", "New Name", &[], "");
        db.replace_liked_tracks(&[renamed.clone(), track("b")]).unwrap();
        assert_eq!(db.liked_tracks().unwrap(), [renamed, track("b")]);
        assert_eq!(found(db, "new"), ["a"]);
        assert_eq!(found(db, "old"), [""; 0]);
    });
}

#[test]
fn a_listing_holds_each_item_once_at_its_first_place() {
    // Paging through a listing that changes meanwhile can return the same item twice.
    everywhere(|db| {
        db.replace_liked_tracks(&tracks("a b a c b")).unwrap();
        assert_eq!(liked(db), ["a", "b", "c"]);
    });
}

#[test]
fn a_failing_replace_leaves_the_old_listing() {
    let disk = Disk::new();
    let db = disk.open();
    db.replace_liked_tracks(&tracks("a b c")).unwrap();
    disk.raw()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON library_item
             WHEN new.uri = 'spotify:track:refused' BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    let result = db.replace_liked_tracks(&tracks("refused x a"));
    assert!(matches!(result, Err(PortError::Storage(_))), "{result:?}");
    assert_eq!(liked(&db), ["a", "b", "c"]);
    assert_eq!(found(&db, "track").len(), 3);
    assert_eq!(found(&db, "x"), [""; 0]);
}

#[test]
fn put_inserts_at_the_top_or_moves_there() {
    everywhere(|db| {
        db.replace_liked_tracks(&tracks("a b c")).unwrap();
        db.put_track(&track("d")).unwrap();
        assert_eq!(liked(db), ["d", "a", "b", "c"]);
        db.put_track(&track("b")).unwrap();
        assert_eq!(liked(db), ["b", "d", "a", "c"]);
        db.put_track(&track("b")).unwrap();
        assert_eq!(liked(db), ["b", "d", "a", "c"]);
    });
}

#[test]
fn put_works_for_every_kind_without_mixing_them() {
    everywhere(|db| {
        // Same bare identifier everywhere: only the kind tells them apart.
        db.put_track(&track("a")).unwrap();
        db.put_album(&album("a")).unwrap();
        db.put_artist(&artist("a")).unwrap();
        db.put_playlist(&playlist("a")).unwrap();
        db.remove(&artist("a").uri()).unwrap();
        db.replace_albums(&[album("b")]).unwrap();
        assert_eq!(db.liked_tracks().unwrap(), [track("a")]);
        assert_eq!(db.albums().unwrap(), [album("b")]);
        assert_eq!(db.artists().unwrap(), []);
        assert_eq!(db.playlists().unwrap(), [playlist("a")]);
    });
}

#[test]
fn a_synced_listing_keeps_its_order_after_local_changes() {
    everywhere(|db| {
        db.replace_liked_tracks(&tracks("a b c d")).unwrap();
        db.put_track(&track("e")).unwrap();
        db.remove(&track("b").uri()).unwrap();
        db.replace_liked_tracks(&tracks("f e a x c d")).unwrap();
        assert_eq!(liked(db).join(" "), "f e a x c d");
        db.put_track(&track("c")).unwrap();
        assert_eq!(liked(db).join(" "), "c f e a x d");
    });
}

#[test]
fn removed_items_are_gone_from_listings_and_search() {
    everywhere(|db| {
        db.replace_liked_tracks(&tracks("a b")).unwrap();
        db.remove(&track("a").uri()).unwrap();
        db.remove(&track("unknown").uri()).unwrap();
        assert_eq!(liked(db), ["b"]);
        assert_eq!(found(db, "track"), ["b"]);
    });
}

#[test]
fn contains_answers_every_uri_in_order() {
    everywhere(|db| {
        db.replace_liked_tracks(&tracks("a b")).unwrap();
        db.put_album(&album("a")).unwrap();
        let uris = [
            track("b").uri(),
            artist("a").uri(),
            album("a").uri(),
            track("z").uri(),
            track("b").uri(),
            MediaUri::Track("' OR 1=1 --".into()),
            MediaUri::Track("\"],[\"".into()),
        ];
        let expected = vec![true, false, true, false, true, false, false];
        assert_eq!(db.contains(&uris), Ok(expected));
        assert_eq!(db.contains(&[]), Ok(vec![]));
    });
}

#[test]
fn clear_forgets_the_whole_library() {
    everywhere(|db| {
        db.put_track(&track("a")).unwrap();
        db.put_album(&album("a")).unwrap();
        db.put_artist(&artist("a")).unwrap();
        db.put_playlist(&playlist("a")).unwrap();
        LibraryCache::clear(db).unwrap();
        assert_eq!(db.liked_tracks().unwrap(), []);
        assert_eq!(db.playlists().unwrap(), []);
        assert_eq!(db.contains(&[album("a").uri()]), Ok(vec![false]));
        assert!(db.search("a", 10).unwrap().is_empty());
        db.put_track(&track("a")).unwrap();
        assert_eq!(found(db, "track"), ["a"]);
    });
}

#[test]
fn tracks_are_found_by_title_artist_and_album_whatever_the_accents() {
    everywhere(|db| {
        db.put_track(&song("t", "Été Lointain", &["Zoé Brûlard", "Mîlo"], "Façades")).unwrap();
        for query in [
            "ete lointain",
            "ÉTÉ",
            "loin",
            "zoe",
            "brul",
            "MILO",
            "facades",
            "lointain, zoé!",
            "faça mil été",
        ] {
            assert_eq!(found(db, query), ["t"], "{query:?}");
        }
        for query in ["ointain", "ete proche", "", "  ", "?!"] {
            assert_eq!(found(db, query), [""; 0], "{query:?}");
        }
    });
}

#[test]
fn words_are_the_same_in_the_index_and_in_the_domain_for_every_script() {
    // The last two hold letters that the default tokenizer of FTS5 takes for separators.
    for title in ["Ночь", "夜の街", "ليل", "𐓏𐓘𐓻𐓘𐓻𐓟", "a🅐b"] {
        everywhere(|db| {
            db.put_track(&song("t", title, &[], "")).unwrap();
            assert_eq!(found(db, title), ["t"], "{title}");
            assert_eq!(found(db, &title.chars().take(2).collect::<String>()), ["t"], "{title}");
        });
    }
}

#[test]
fn every_kind_is_searched() {
    everywhere(|db| {
        let mut record = album("a");
        record.title = "Quiet Harbor".into();
        record.artists[0].name = "Nela Quist".into();
        let mut singer = artist("b");
        singer.name = "Quillon".into();
        let mut mix = playlist("c");
        mix.name = "Quick mornings".into();
        let tune = song("d", "Quarry", &["Nela Quist"], "Quiet Harbor");
        db.put_album(&record).unwrap();
        db.put_artist(&singer).unwrap();
        db.put_playlist(&mix).unwrap();
        db.put_track(&tune).unwrap();
        assert_eq!(
            db.search("qu", 10).unwrap(),
            SearchResults {
                tracks: vec![tune.clone()],
                artists: vec![singer],
                albums: vec![record.clone()],
                playlists: vec![mix],
            }
        );
        let by_artist =
            SearchResults { tracks: vec![tune], albums: vec![record], ..SearchResults::default() };
        assert_eq!(db.search("nela", 10).unwrap(), by_artist);
    });
}

#[test]
fn searches_like_the_double_of_the_other_tests() {
    everywhere(|db| contract::library_search(db));
}

#[test]
fn better_matches_come_first_then_the_most_recent() {
    everywhere(|db| {
        db.replace_liked_tracks(&[
            song("words", "River of Blue", &["Ana"], "One"),
            song("spread", "River", &["Blue Ana"], "One"),
            song("phrase", "The Blue River", &["Ana"], "One"),
            song("prefix", "Blue Riverside", &["Ana"], "One"),
            song("other", "Blue Sky", &["Ana"], "One"),
            song("exact-artist", "Dawn", &["Bo", "Blue River"], "One"),
            song("exact-title", "Blue River", &["Ana"], "One"),
        ])
        .unwrap();
        assert_eq!(
            found(db, "Blue River"),
            ["exact-artist", "exact-title", "prefix", "phrase", "words", "spread"]
        );
        db.put_track(&song("spread", "River", &["Blue Ana"], "One")).unwrap();
        assert_eq!(found(db, "blue river").last().unwrap(), "words");
    });
}

#[test]
fn the_limit_applies_to_each_kind_and_keeps_the_best() {
    everywhere(|db| {
        db.put_track(&song("best", "Track", &[], "")).unwrap();
        for more in tracks("d c b a") {
            db.put_track(&more).unwrap();
        }
        db.replace_albums(&["a", "b", "c"].map(|id| Album { title: "Track".into(), ..album(id) }))
            .unwrap();
        let results = db.search("track", 2).unwrap();
        assert_eq!(ids(&results.tracks), ["best", "a"]);
        assert_eq!(results.albums.len(), 2);
        assert!(db.search("track", 0).unwrap().is_empty());
        assert_eq!(db.search("track", usize::MAX).unwrap().tracks.len(), 5);
    });
}

#[test]
fn search_operators_are_plain_words() {
    everywhere(|db| {
        db.put_track(&song("a", "Near and Not", &["Or"], "")).unwrap();
        db.put_track(&song("b", "Title", &[], "")).unwrap();
        for query in ["NOT", "near AND", "near OR", "\"near", "near*", "^near", "NEAR(near not)"] {
            assert_eq!(found(db, query), ["a"], "{query:?}");
        }
        for query in ["title:x", "b* OR a*", "'; DROP TABLE library_item; --", "{text}:near"] {
            assert_eq!(found(db, query), [""; 0], "{query:?}");
        }
    });
}

#[test]
fn a_pasted_page_of_text_is_a_valid_query() {
    everywhere(|db| {
        db.put_track(&song("a", "Alpha Beta", &[], "")).unwrap();
        let page = "alpha beta ".repeat(20_000);
        assert_eq!(found(db, &page), ["a"]);
        assert_eq!(found(db, &format!("{page} gamma")), [""; 0]);
        assert_eq!(found(db, &"a".repeat(100_000)), [""; 0]);
    });
}
