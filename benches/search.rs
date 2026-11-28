//! SC-001: search latency on a synthetic history of [`MESSAGE_COUNT`] messages.
//!
//! The p95 is the nearest-rank 95th percentile (`ceil(0.95 * n)`) of one
//! `search` call per sample. Samples are [`ROUNDS`] passes over [`query_mix`],
//! ordered by elapsed time, then query index, then round. Criterion records
//! the same calls again with flat sampling.

#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;

use std::cmp::Ordering;
use std::hint::black_box;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, SamplingMode, criterion_group, criterion_main};
use support::fixture::{self, Options};
use wa_mcp::index::open_read_only;
use wa_mcp::index::query::search::{self, ChatFilter, Direction, Filter, Rank, Sender};
use wa_mcp::index::rows::{Scope, ScopeMode, SyncBatch};
use wa_mcp::index::sync::{self, Full};
use wa_mcp::source::mapping::KIND_TEXT;
use wa_mcp::source::{decode, schema};

/// Tasks.md T045 and quickstart.md §6 require one million messages.
const MESSAGE_COUNT: u64 = 1_000_000;
const ROUNDS: u32 = 10;
const P95_TARGET: Duration = Duration::from_millis(200);

/// Unix window covering generator slots whose timestamps are `1_700_000_100 + slot`.
const WINDOW_START: i64 = 1_700_000_100;
const WINDOW_END: i64 = 1_700_000_200;

struct Indexed {
    _dir: tempfile::TempDir,
    conn: rusqlite::Connection,
}

struct Query {
    name: &'static str,
    filter: Filter,
}

#[derive(Clone, Copy)]
struct Sample {
    round: u32,
    query: u32,
    nanos: u128,
}

fn bench_search(c: &mut Criterion) {
    let index = prepare_index();
    let mix = query_mix();
    require_hit(&index, &mix, "common");
    warm(&index, &mix);
    let samples = time_mix(&index, &mix);
    report(&samples, &mix);

    let mut group = c.benchmark_group("search");
    group
        .sampling_mode(SamplingMode::Flat)
        .sample_size(10)
        .warm_up_time(Duration::from_millis(200))
        .measurement_time(Duration::from_secs(2));
    for query in &mix {
        group.bench_with_input(
            BenchmarkId::new("query", query.name),
            &query.filter,
            |b, filter| {
                b.iter(|| {
                    let page = search::search(&index.conn, filter).expect("search");
                    black_box(page.hits.len());
                });
            },
        );
    }
    group.finish();
}

fn prepare_index() -> Indexed {
    let root = scratch();
    log(&format!("SC-001 setup: building {MESSAGE_COUNT} messages"));
    let started = Instant::now();
    let fixture = fixture::build(
        root.path(),
        &Options {
            messages: MESSAGE_COUNT,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    log(&format!(
        "SC-001 setup: fixture_ms={}",
        started.elapsed().as_millis()
    ));
    let decoded = Instant::now();
    let batch = decode_fixture(&fixture);
    log(&format!(
        "SC-001 setup: decode_ms={} messages={}",
        decoded.elapsed().as_millis(),
        batch.messages.len()
    ));
    assert_eq!(
        batch.messages.len(),
        usize::try_from(MESSAGE_COUNT).expect("message count"),
        "decoded message count"
    );
    let source = fixture
        .chat_storage
        .to_str()
        .expect("fixture path is utf-8")
        .to_string();
    let index_dir = scratch();
    let scope = default_scope();
    let now = wall_unix();
    let synced = Instant::now();
    sync::full(&Full {
        dir: index_dir.path(),
        batch: &batch,
        scope: &scope,
        source_path: Some(source.as_str()),
        now_unix: now,
    })
    .expect("full sync");
    log(&format!(
        "SC-001 setup: full_sync_ms={}",
        synced.elapsed().as_millis()
    ));
    let conn = open_read_only(&index_dir.path().join("index.db")).expect("open index");
    Indexed {
        _dir: index_dir,
        conn,
    }
}

fn query_mix() -> Vec<Query> {
    let chat = |name: &str| ChatFilter::Name(name.to_string());
    vec![
        Query {
            name: "rare-accent",
            filter: Filter {
                query: "reunión".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "rare-word",
            filter: Filter {
                query: "mañana".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "common",
            filter: Filter {
                query: "mensaje".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "two-terms",
            filter: Filter {
                query: "mensaje 00042".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "phrase",
            filter: Filter {
                query: "hola grupo".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "miss",
            filter: Filter {
                query: "zzqq-no-such-token".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "chat",
            filter: Filter {
                query: "reunión".to_string(),
                chats: vec![chat("Ana Pérez")],
                ..Filter::default()
            },
        },
        Query {
            name: "sender",
            filter: Filter {
                query: "mensaje".to_string(),
                sender: Some(Sender::Me),
                ..Filter::default()
            },
        },
        Query {
            name: "date-rank",
            filter: Filter {
                query: "mensaje".to_string(),
                rank: Rank::Date,
                ..Filter::default()
            },
        },
        Query {
            name: "date-window",
            filter: Filter {
                query: "mensaje".to_string(),
                after: Some(WINDOW_START),
                before: Some(WINDOW_END),
                ..Filter::default()
            },
        },
        Query {
            name: "prefix",
            filter: Filter {
                query: "mens*".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "either",
            filter: Filter {
                query: "reunión OR foto".to_string(),
                ..Filter::default()
            },
        },
        Query {
            name: "kind",
            filter: Filter {
                query: "mensaje".to_string(),
                kinds: vec![KIND_TEXT.to_string()],
                ..Filter::default()
            },
        },
        Query {
            name: "direction",
            filter: Filter {
                query: "mensaje".to_string(),
                direction: Some(Direction::In),
                ..Filter::default()
            },
        },
        Query {
            name: "named-sender",
            filter: Filter {
                query: "hola".to_string(),
                sender: Some(Sender::Name("Ana Pérez".to_string())),
                ..Filter::default()
            },
        },
        Query {
            name: "group-chat",
            filter: Filter {
                query: "grupo".to_string(),
                chats: vec![chat("Familia")],
                ..Filter::default()
            },
        },
    ]
}

fn require_hit(index: &Indexed, mix: &[Query], name: &str) {
    let query = mix
        .iter()
        .find(|query| query.name == name)
        .expect("named query");
    let page = search::search(&index.conn, &query.filter).expect("search");
    assert!(!page.hits.is_empty(), "{name} returned no rows");
}

fn warm(index: &Indexed, mix: &[Query]) {
    let started = Instant::now();
    for query in mix {
        let page = search::search(&index.conn, &query.filter).expect("search");
        black_box(page.hits.len());
    }
    log(&format!(
        "SC-001 warmup_ms={}",
        started.elapsed().as_millis()
    ));
}

fn time_mix(index: &Indexed, mix: &[Query]) -> Vec<Sample> {
    let mut samples = Vec::with_capacity(mix.len() * usize::try_from(ROUNDS).expect("rounds"));
    for round in 0..ROUNDS {
        for (query_index, query) in mix.iter().enumerate() {
            let started = Instant::now();
            let page = search::search(&index.conn, &query.filter).expect("search");
            let nanos = started.elapsed().as_nanos();
            black_box(page.hits.len());
            samples.push(Sample {
                round,
                query: u32::try_from(query_index).expect("query index"),
                nanos,
            });
        }
        log(&format!("SC-001 measured_round={round}"));
    }
    samples
}

fn report(samples: &[Sample], mix: &[Query]) {
    assert!(!samples.is_empty(), "no search samples");
    let mut ordered = samples.to_vec();
    ordered.sort_by(by_latency);
    let p95 = percentile_95(&ordered);
    let met = Duration::from_nanos(u64::try_from(p95).unwrap_or(u64::MAX)) <= P95_TARGET;
    log(&format!(
        "SC-001 p95_ns={p95} samples={} rounds={ROUNDS} queries={} target_ns={} met={}",
        samples.len(),
        mix.len(),
        P95_TARGET.as_nanos(),
        if met { "yes" } else { "no" }
    ));
    for (query_index, query) in mix.iter().enumerate() {
        let id = u32::try_from(query_index).expect("query index");
        let mut part: Vec<Sample> = samples
            .iter()
            .copied()
            .filter(|sample| sample.query == id)
            .collect();
        part.sort_by(by_latency);
        let p95 = percentile_95(&part);
        let max = part.last().expect("query samples").nanos;
        log(&format!(
            "SC-001 query={} n={} p95_ns={p95} max_ns={max}",
            query.name,
            part.len()
        ));
    }
}

fn by_latency(left: &Sample, right: &Sample) -> Ordering {
    left.nanos
        .cmp(&right.nanos)
        .then(left.query.cmp(&right.query))
        .then(left.round.cmp(&right.round))
}

fn percentile_95(ordered: &[Sample]) -> u128 {
    assert!(!ordered.is_empty(), "empty percentile");
    let rank = (ordered.len() * 95).div_ceil(100);
    ordered[rank - 1].nanos
}

fn decode_fixture(fixture: &fixture::Fixture) -> SyncBatch {
    let own = own_jid(&fixture.preferences);
    let conn = rusqlite::Connection::open_with_flags(
        &fixture.chat_storage,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open chat storage");
    let absent = schema::check(&conn).expect("schema");
    decode::decode(
        &conn,
        &absent,
        Some(fixture.contacts.as_path()),
        own.as_deref(),
    )
    .expect("decode")
}

fn own_jid(path: &std::path::Path) -> Option<String> {
    let value = plist::Value::from_file(path).expect("preferences plist");
    let mut dict = value
        .into_dictionary()
        .expect("preferences plist is a dictionary");
    match dict.remove("OwnJabberID") {
        Some(plist::Value::String(jid)) => Some(jid),
        other => panic!("OwnJabberID missing or not a string: {other:?}"),
    }
}

fn default_scope() -> Scope {
    let config = wa_mcp::cli::config::Scope::default();
    let mode = match config.mode {
        wa_mcp::cli::config::ScopeMode::All => ScopeMode::All,
        wa_mcp::cli::config::ScopeMode::Allowlist => ScopeMode::Allowlist,
    };
    Scope {
        mode,
        exclude_chats: config.exclude_chats,
        exclude_contacts: config.exclude_contacts,
        allow_chats: config.allow_chats,
    }
}

fn wall_unix() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

fn scratch() -> tempfile::TempDir {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/t045-scratch");
    std::fs::create_dir_all(&root).expect("scratch parent");
    tempfile::TempDir::new_in(root).expect("scratch directory")
}

fn log(message: &str) {
    eprintln!("{message}");
    let _ = io::stderr().flush();
}

criterion_group!(search_benches, bench_search);
criterion_main!(search_benches);
