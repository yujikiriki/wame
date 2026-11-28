//! SC-002 and SC-003 on a synthetic history of [`MESSAGE_COUNT`] messages.
//!
//! SC-002 times [`sync::full`] into an empty directory. Before decode, this
//! bench rewrites `ZMESSAGEDATE` so the million messages are spread evenly
//! over [`HISTORY_DAYS`] days. SC-003 appends [`NEW_MESSAGES`] rows after that
//! end with [`fixture::insert_message`], and `now` is one second after the
//! newest of those rows. Copying the baseline index is outside the timed
//! section. The re-read window is [`wa_mcp::cli::config::Index`]'s default.
//! Criterion uses flat sampling; each recorded duration is one call. Scratch
//! directories live under `target/`.

#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use rusqlite::Connection;
use support::fixture::{self, NewMessage, Options};
use wa_mcp::index::open_read_only;
use wa_mcp::index::rows::{Scope, ScopeMode, SyncBatch};
use wa_mcp::index::sync::{self, Full, Incremental};
use wa_mcp::source::mapping::{self, CHAT_GROUP};
use wa_mcp::source::{decode, schema};

/// Tasks.md T045 and quickstart.md §6 require one million messages.
const MESSAGE_COUNT: u64 = 1_000_000;
const NEW_MESSAGES: u64 = 1_000;
const FULL_TARGET: Duration = Duration::from_secs(5 * 60);
const INCREMENTAL_TARGET: Duration = Duration::from_secs(5);
/// Even span of the original history: three 365-day years.
const HISTORY_DAYS: i64 = 3 * 365;
const DAY_SECS: i64 = 86_400;
const HISTORY_SPAN_SECS: i64 = HISTORY_DAYS * DAY_SECS;
/// Unix seconds of the newest original message. Appended rows start at the next second.
const HISTORY_END_UNIX: i64 = 1_700_000_000;
/// Fixture Cocoa dates are Unix seconds minus this offset.
const COCOA_UNIX_OFFSET: f64 = 978_307_200.0;

struct Prepared {
    fixture: fixture::Fixture,
    _root: tempfile::TempDir,
    batch: SyncBatch,
    source: String,
    now: i64,
    scope: Scope,
    window_days: u32,
}

struct ChatRow {
    pk: i64,
    session_type: i64,
    jid: Option<String>,
}

fn bench_sync(c: &mut Criterion) {
    let prepared = prepare();
    let full_times = Mutex::new(Vec::<Duration>::new());
    let incremental_times = Mutex::new(Vec::<Duration>::new());
    let template = build_template(&prepared);
    let updated = append_and_decode(&prepared);

    let mut group = c.benchmark_group("sync");
    group
        .sampling_mode(SamplingMode::Flat)
        .sample_size(10)
        .warm_up_time(Duration::from_millis(1))
        .measurement_time(Duration::from_secs(1));

    let full_checked = AtomicBool::new(false);
    group.bench_function("full", |b| {
        b.iter_custom(|iters| {
            let mut measured = Duration::ZERO;
            for _ in 0..iters {
                let dir = scratch();
                let started = Instant::now();
                sync::full(&full_job(&prepared, dir.path())).expect("full sync");
                let elapsed = started.elapsed();
                measured += elapsed;
                full_times.lock().expect("full times").push(elapsed);
                if !full_checked.swap(true, Ordering::Relaxed) {
                    assert_eq!(
                        message_count(dir.path()),
                        i64::try_from(prepared.batch.messages.len()).expect("count")
                    );
                }
                black_box(dir.path());
            }
            measured
        });
    });

    let incremental_checked = AtomicBool::new(false);
    let expected = i64::try_from(updated.messages.len()).expect("updated count");
    group.bench_function("incremental", |b| {
        b.iter_custom(|iters| {
            let mut measured = Duration::ZERO;
            for _ in 0..iters {
                let dir = scratch();
                copy_index(template.path(), dir.path());
                let started = Instant::now();
                sync::incremental(&incremental_job(&prepared, dir.path(), &updated))
                    .expect("incremental sync");
                let elapsed = started.elapsed();
                measured += elapsed;
                incremental_times
                    .lock()
                    .expect("incremental times")
                    .push(elapsed);
                if !incremental_checked.swap(true, Ordering::Relaxed) {
                    assert_eq!(message_count(dir.path()), expected);
                }
                black_box(dir.path());
            }
            measured
        });
    });
    group.finish();

    report(
        "SC-002",
        FULL_TARGET,
        &full_times.lock().expect("full times"),
    );
    report(
        "SC-003",
        INCREMENTAL_TARGET,
        &incremental_times.lock().expect("incremental times"),
    );
}

fn prepare() -> Prepared {
    let root = scratch();
    log(&format!("SC-002 setup: building {MESSAGE_COUNT} messages"));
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
        "SC-002 setup: fixture_ms={}",
        started.elapsed().as_millis()
    ));
    spread_message_dates(&fixture);
    let decoded = Instant::now();
    let batch = decode_fixture(&fixture);
    log(&format!(
        "SC-002 setup: decode_ms={} messages={}",
        decoded.elapsed().as_millis(),
        batch.messages.len()
    ));
    assert_eq!(
        batch.messages.len(),
        usize::try_from(MESSAGE_COUNT).expect("message count"),
        "decoded message count"
    );
    let (oldest, newest) = ts_bounds(&batch);
    assert_eq!(newest, HISTORY_END_UNIX, "newest original timestamp");
    assert_eq!(
        oldest,
        HISTORY_END_UNIX - HISTORY_SPAN_SECS,
        "oldest original timestamp"
    );
    let source = fixture
        .chat_storage
        .to_str()
        .expect("fixture path is utf-8")
        .to_string();
    let window_days = wa_mcp::cli::config::Index::default().reply_window_days;
    let window = i64::from(window_days) * DAY_SECS;
    assert!(
        oldest < newest - window,
        "history must extend past the re-read window"
    );
    log(&format!(
        "SC-002 setup: history_oldest={oldest} history_newest={newest} window_secs={window}"
    ));
    Prepared {
        fixture,
        _root: root,
        batch,
        source,
        now: now_after_new_messages(),
        scope: default_scope(),
        window_days,
    }
}

fn scratch() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/t045-scratch");
    std::fs::create_dir_all(&root).expect("scratch parent");
    tempfile::TempDir::new_in(root).expect("scratch directory")
}

fn spread_message_dates(fixture: &fixture::Fixture) {
    let started = Instant::now();
    let conn = fixture::open_writer(fixture).expect("fixture writer");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM \"ZWAMESSAGE\"", [], |row| row.get(0))
        .expect("message count");
    let expected = i64::try_from(MESSAGE_COUNT).expect("message count");
    assert_eq!(count, expected, "fixture message count");
    let denom = count - 1;
    let start = HISTORY_END_UNIX - HISTORY_SPAN_SECS;
    let changed = conn
        .execute(
            "WITH ranked AS (
                SELECT \"Z_PK\" AS pk, ROW_NUMBER() OVER (ORDER BY \"Z_PK\") - 1 AS ord
                FROM \"ZWAMESSAGE\"
             )
             UPDATE \"ZWAMESSAGE\"
             SET \"ZMESSAGEDATE\" = (
                SELECT (?1 + ((ranked.ord * ?2) / ?3)) - ?4
                FROM ranked
                WHERE ranked.pk = \"ZWAMESSAGE\".\"Z_PK\"
             )",
            (start, HISTORY_SPAN_SECS, denom, COCOA_UNIX_OFFSET),
        )
        .expect("spread message dates");
    assert_eq!(changed, usize::try_from(count).expect("updated rows"));
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    log(&format!(
        "SC-002 setup: spread_ms={} span_days={HISTORY_DAYS}",
        started.elapsed().as_millis()
    ));
}

fn now_after_new_messages() -> i64 {
    HISTORY_END_UNIX + i64::try_from(NEW_MESSAGES).expect("new messages") + 1
}

fn ts_bounds(batch: &SyncBatch) -> (i64, i64) {
    let mut oldest = i64::MAX;
    let mut newest = i64::MIN;
    for message in &batch.messages {
        oldest = oldest.min(message.ts);
        newest = newest.max(message.ts);
    }
    (oldest, newest)
}

fn build_template(prepared: &Prepared) -> tempfile::TempDir {
    let dir = scratch();
    log("SC-003 setup: full sync for the incremental baseline");
    let started = Instant::now();
    sync::full(&full_job(prepared, dir.path())).expect("baseline full sync");
    log(&format!(
        "SC-003 setup: baseline_full_ms={} messages={}",
        started.elapsed().as_millis(),
        message_count(dir.path())
    ));
    dir
}

fn append_and_decode(prepared: &Prepared) -> SyncBatch {
    log(&format!("SC-003 setup: appending {NEW_MESSAGES} messages"));
    let started = Instant::now();
    append_messages(&prepared.fixture, NEW_MESSAGES);
    log(&format!(
        "SC-003 setup: append_ms={}",
        started.elapsed().as_millis()
    ));
    let batch = decode_fixture(&prepared.fixture);
    let expected = usize::try_from(MESSAGE_COUNT + NEW_MESSAGES).expect("updated count");
    assert_eq!(batch.messages.len(), expected, "decoded message count");
    let (oldest, newest) = ts_bounds(&batch);
    assert_eq!(oldest, HISTORY_END_UNIX - HISTORY_SPAN_SECS);
    assert_eq!(
        newest,
        HISTORY_END_UNIX + i64::try_from(NEW_MESSAGES).expect("new messages")
    );
    assert_eq!(
        prepared.now,
        newest + 1,
        "now is one second after the newest row"
    );
    log(&format!(
        "SC-003 setup: newest={newest} now={}",
        prepared.now
    ));
    batch
}

fn append_messages(fixture: &fixture::Fixture, count: u64) {
    let conn = fixture::open_writer(fixture).expect("fixture writer");
    let chats = load_chats(&conn);
    assert!(!chats.is_empty(), "fixture has no chats");
    let member = load_member(&conn);
    let max_date: f64 = conn
        .query_row(
            "SELECT COALESCE(MAX(\"ZMESSAGEDATE\"), 0) FROM \"ZWAMESSAGE\"",
            [],
            |row| row.get(0),
        )
        .expect("max message date");
    for index in 0..count {
        let chat = &chats[slot(index, chats.len())];
        let mut message = NewMessage {
            chat_pk: chat.pk,
            text: Some(format!("mensaje {}", MESSAGE_COUNT + index)),
            is_from_me: (MESSAGE_COUNT + index).is_multiple_of(2),
            cocoa_date: max_date + 1.0 + f64::from(u32::try_from(index).expect("append index")),
            from_jid: None,
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        };
        if !message.is_from_me && mapping::session_kind(chat.session_type) == Some(CHAT_GROUP) {
            message.group_member = member;
        } else if !message.is_from_me {
            message.from_jid = chat.jid.clone();
        }
        fixture::insert_message(&conn, &message).expect("insert message");
    }
}

fn load_chats(conn: &Connection) -> Vec<ChatRow> {
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZSESSIONTYPE\", \"ZCONTACTJID\" FROM \"ZWACHATSESSION\" ORDER BY \"Z_PK\"",
        )
        .expect("chat query");
    let rows = stmt
        .query_map([], |row| {
            Ok(ChatRow {
                pk: row.get(0)?,
                session_type: row.get(1)?,
                jid: row.get(2)?,
            })
        })
        .expect("chat rows");
    rows.collect::<Result<Vec<_>, _>>().expect("chat row")
}

fn load_member(conn: &Connection) -> Option<i64> {
    match conn.query_row(
        "SELECT \"Z_PK\" FROM \"ZWAGROUPMEMBER\" ORDER BY \"Z_PK\" LIMIT 1",
        [],
        |row| row.get(0),
    ) {
        Ok(pk) => Some(pk),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(err) => panic!("group member: {err}"),
    }
}

fn slot(index: u64, len: usize) -> usize {
    let len = u64::try_from(len).expect("chat count");
    usize::try_from(index % len).expect("slot")
}

fn full_job<'a>(prepared: &'a Prepared, dir: &'a Path) -> Full<'a> {
    Full {
        dir,
        batch: &prepared.batch,
        scope: &prepared.scope,
        source_path: Some(prepared.source.as_str()),
        now_unix: HISTORY_END_UNIX,
    }
}

fn incremental_job<'a>(
    prepared: &'a Prepared,
    dir: &'a Path,
    batch: &'a SyncBatch,
) -> Incremental<'a> {
    Incremental {
        dir,
        batch,
        scope: &prepared.scope,
        source_path: Some(prepared.source.as_str()),
        now_unix: prepared.now,
        reply_window_days: prepared.window_days,
    }
}

fn copy_index(from: &Path, to: &Path) {
    std::fs::copy(from.join("index.db"), to.join("index.db")).expect("copy index");
}

fn message_count(dir: &Path) -> i64 {
    let conn = open_read_only(&dir.join("index.db")).expect("open index");
    conn.query_row("SELECT COUNT(*) FROM message", [], |row| row.get(0))
        .expect("message count")
}

fn report(label: &str, target: Duration, times: &[Duration]) {
    assert!(!times.is_empty(), "{label} produced no samples");
    let mut nanos: Vec<u128> = times.iter().map(Duration::as_nanos).collect();
    let listed = nanos
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",");
    nanos.sort_unstable();
    let median = median(&nanos);
    let met = Duration::from_nanos(u64::try_from(median).unwrap_or(u64::MAX)) <= target;
    log(&format!(
        "{label} median_ns={median} min_ns={} max_ns={} samples={} target_ns={} met={}",
        nanos[0],
        nanos[nanos.len() - 1],
        nanos.len(),
        target.as_nanos(),
        if met { "yes" } else { "no" }
    ));
    log(&format!("{label} sample_ns={listed}"));
}

fn median(sorted: &[u128]) -> u128 {
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2
    } else {
        sorted[mid]
    }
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

fn own_jid(path: &Path) -> Option<String> {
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

fn log(message: &str) {
    eprintln!("{message}");
    let _ = io::stderr().flush();
}

criterion_group!(sync_benches, bench_sync);
criterion_main!(sync_benches);
