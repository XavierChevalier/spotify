//! Cost of reading the two answers users wait for the most, without the network.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use serde_json::{Value, json};
use sillon_application::ports::PortResult;
use sillon_web_api::parse;

#[path = "../tests/support/json.rs"]
#[expect(dead_code, reason = "the tests use the rest")]
mod answers;

fn many(count: usize, make: impl Fn(&str) -> Value) -> Vec<Value> {
    (0..count).map(|i| make(&format!("{i:022}"))).collect()
}

fn benchmark<T>(
    c: &mut Criterion,
    name: &str,
    body: &[u8],
    parse: impl Fn(&[u8]) -> PortResult<T>,
) {
    assert!(parse(body).is_ok(), "an error would be fast to return");
    let mut group = c.benchmark_group("parse");
    group.throughput(Throughput::Bytes(body.len() as u64));
    group.bench_function(name, |b| b.iter(|| parse(black_box(body))));
    group.finish();
}

fn playlist_page(c: &mut Criterion) {
    let entries = many(100, |id| answers::entry(&answers::track(id)));
    let body = answers::page(&entries, 1_000).to_string();
    benchmark(c, "playlist page of 100 tracks", body.as_bytes(), parse::entries);
}

fn search(c: &mut Criterion) {
    let body = json!({
        "tracks": answers::page(&many(10, answers::track), 900),
        "artists": answers::page(&many(10, answers::artist), 900),
        "albums": answers::page(&many(10, answers::album), 900),
        "playlists": answers::page(&many(10, answers::playlist), 900),
    })
    .to_string();
    benchmark(c, "search answer", body.as_bytes(), parse::search);
}

criterion_group!(benches, playlist_page, search);
criterion_main!(benches);
