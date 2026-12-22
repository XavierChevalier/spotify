//! What every implementation of a port must do, whatever it is made of. The doubles and the real
//! adapters run the same checks: a test that passes with the first says something of the second.

#![allow(clippy::expect_used, reason = "a check that cannot run must fail its test")]

use super::sample;
use crate::ports::LibraryCache;

/// Ranking and matching of [`LibraryCache::search`], on an empty cache.
pub fn library_search(cache: &impl LibraryCache) {
    let track = |id: &str, title: &str, album: &str, artist: &str| {
        let mut track = sample::track(id);
        track.title = title.into();
        track.album.title = album.into();
        track.artists[0].name = artist.into();
        track
    };
    // In the order of the listing: the most recent first.
    let tracks = [
        track("1", "Fenêtre", "Marée", "Ana"),
        track("2", "Le bel éveil", "Un", "Bea"),
        track("3", "Éveil", "Deux", "Ana"),
        track("4", "Nuit", "Trois", "Éveil des sens"),
        track("5", "Éveil lent", "Quatre", "Cyd"),
    ];
    cache.replace_liked_tracks(&tracks).expect("a working cache");
    let ids = |query: &str, limit: usize| {
        let found = cache.search(query, limit).expect("a working cache").tracks;
        found.iter().map(|track| track.id.to_string()).collect::<Vec<_>>().join(" ")
    };

    assert_eq!(ids("éveil", 9), "3 4 5 2", "exact, then at the start, then inside");
    assert_eq!(ids("EVEIL", 2), "3 4", "the best ones when there are too many");
    assert_eq!(ids("maree", 9), "1", "by the name of the album");
    assert_eq!(ids("ana", 9), "1 3", "by the name of the artist, the most recent first");
    assert_eq!(ids("lent cyd", 9), "5", "words taken from several names");
    assert_eq!(ids("veil", 9), "", "not from the middle of a word");
    assert_eq!(ids(" … ", 9), "", "nothing was asked");
}
