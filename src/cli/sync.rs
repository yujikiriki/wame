//! `wa-mcp sync`.
//!
//! Locate the source, take `index.lock`, snapshot, run the schema guard, decode,
//! and sync. Incremental when an index exists, its `schema_version` matches, and
//! `meta.scope` equals the current scope. `--full`, a missing index, a different
//! schema version, or a missing or different scope is a full rebuild.
//!
//! `--watch` repeats that sync in the foreground, sleeping `--every` between runs
//! (default 15 minutes). A failed run is written to stderr and the loop continues,
//! including when `index.lock` is already held. SIGINT and SIGTERM let the current
//! sync finish, then the process exits so the lock is released and an unpublished
//! `index.db.new` is removed.
//!
//! `WA_MCP_WATCH_ITERATIONS`, when set to a positive integer, caps how many runs
//! `--watch` performs. Tests use it to bound the loop; a normal run leaves it unset.

use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use super::config::{self, Config};
use super::paths;
use crate::index::rows::{Scope, ScopeMode, SyncBatch};
use crate::index::schema::SCHEMA_VERSION;
use crate::index::sync::{Full, Incremental, IndexLock, high_water, scope_json};
use crate::source::locate::{self, LocateError};
use crate::source::{decode, schema, snapshot};

pub struct Args {
    pub full: bool,
    pub watch: bool,
    pub every: Option<String>,
}

struct Summary {
    chats: i64,
    added: i64,
    updated: i64,
    removed: i64,
    duration_ms: u128,
    warnings: Vec<String>,
}

struct Failure {
    code: i32,
    message: String,
}

#[derive(PartialEq, Eq)]
struct StoredMessage {
    text: Option<String>,
    kind: String,
    deleted: i64,
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    if args.watch {
        return watch(&home, &args);
    }
    report(execute(&home, &args))
}

fn report(result: Result<Summary, Failure>) -> anyhow::Result<()> {
    match result {
        Ok(summary) => {
            print_summary(&summary);
            Ok(())
        }
        Err(failure) if failure.code == 1 => anyhow::bail!("{}", failure.message),
        Err(failure) => {
            eprintln!("{}", failure.message);
            std::process::exit(failure.code);
        }
    }
}

const DEFAULT_EVERY: &str = "15m";

static STOP: AtomicBool = AtomicBool::new(false);

fn watch(home: &Path, args: &Args) -> anyhow::Result<()> {
    let every = parse_every(args.every.as_deref().unwrap_or(DEFAULT_EVERY))?;
    let limit = iteration_limit()?;
    arm_stop()?;
    let mut completed = 0u64;
    loop {
        if stop_requested() {
            return Ok(());
        }
        match execute(home, args) {
            Ok(summary) => print_summary(&summary),
            Err(failure) => {
                eprintln!("{}", failure.message);
                let _ = io::stderr().flush();
            }
        }
        completed = completed.saturating_add(1);
        if limit.is_some_and(|cap| completed >= cap) || stop_requested() {
            return Ok(());
        }
        if !wait_interval(every) {
            return Ok(());
        }
    }
}

fn parse_every(text: &str) -> anyhow::Result<Duration> {
    let Some(millis) = interval_millis(text) else {
        anyhow::bail!(
            "invalid sync interval {text:?}: expected a positive integer and a unit of ms, s, m, or h, for example 15m or 1h"
        );
    };
    Ok(Duration::from_millis(millis))
}

/// Milliseconds for a positive integer plus `ms`, `s`, `m`, or `h`.
fn interval_millis(text: &str) -> Option<u64> {
    let (digits, factor) = if let Some(rest) = text.strip_suffix("ms") {
        (rest, 1u128)
    } else if let Some(rest) = text.strip_suffix('h') {
        (rest, 3_600_000u128)
    } else if let Some(rest) = text.strip_suffix('m') {
        (rest, 60_000u128)
    } else if let Some(rest) = text.strip_suffix('s') {
        (rest, 1_000u128)
    } else {
        return None;
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let count: u128 = digits.parse().ok()?;
    let millis = count.checked_mul(factor)?;
    if millis == 0 || millis > u128::from(u64::MAX) {
        return None;
    }
    u64::try_from(millis).ok()
}

fn iteration_limit() -> anyhow::Result<Option<u64>> {
    match std::env::var("WA_MCP_WATCH_ITERATIONS") {
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("WA_MCP_WATCH_ITERATIONS is not valid Unicode")
        }
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => match value.parse::<u64>() {
            Ok(count) if count > 0 => Ok(Some(count)),
            _ => anyhow::bail!("WA_MCP_WATCH_ITERATIONS must be a positive integer"),
        },
    }
}

fn arm_stop() -> anyhow::Result<()> {
    STOP.store(false, Ordering::Relaxed);
    unsafe extern "C" {
        fn signal(sig: i32, handler: unsafe extern "C" fn(i32)) -> usize;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    // `signal` returns `SIG_ERR`, the all-ones function pointer.
    const SIG_ERR: usize = usize::MAX;
    // SAFETY: `on_stop` only stores an atomic flag. SIGINT and SIGTERM stay
    // installed for the rest of this process and replace the default terminate
    // action so the current sync can finish and drop `index.lock`.
    let failed =
        unsafe { signal(SIGINT, on_stop) == SIG_ERR || signal(SIGTERM, on_stop) == SIG_ERR };
    if failed {
        anyhow::bail!("could not listen for interrupt signals");
    }
    Ok(())
}

unsafe extern "C" fn on_stop(_sig: i32) {
    STOP.store(true, Ordering::Relaxed);
}

fn stop_requested() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Sleeps `total`, waking often enough to notice SIGINT or SIGTERM.
/// Returns false when a stop was requested.
fn wait_interval(total: Duration) -> bool {
    let slice = Duration::from_millis(50);
    let started = Instant::now();
    while started.elapsed() < total {
        if stop_requested() {
            return false;
        }
        let remaining = total.saturating_sub(started.elapsed());
        thread::sleep(remaining.min(slice));
    }
    !stop_requested()
}

fn execute(home: &Path, args: &Args) -> Result<Summary, Failure> {
    let started = Instant::now();
    let config = load_config(home)?;
    let override_path = config.source.path.as_deref().map(Path::new);
    let located = locate::locate_in(home, override_path).map_err(|err| locate_failure(&err))?;
    let app = paths::create_app_dir_in(home).map_err(|err| fail(1, err))?;
    let index_db = app.join("index.db");
    let lock = IndexLock::acquire(&app).map_err(|err| fail(1, err))?;

    let snap = snapshot::take(&located.chat_storage, &app)
        .map_err(|err| snapshot_failure(&located.chat_storage, &err))?;
    let absent = schema::check(snap.connection()).map_err(|err| schema_failure(&err))?;
    let mut batch = decode::decode(
        snap.connection(),
        &absent,
        snap.contacts_db(),
        located.own_jid.as_deref(),
    )
    .map_err(|err| fail(1, err))?;
    let mut warnings = located.warnings.clone();
    warnings.append(&mut batch.warnings);
    batch.warnings = warnings;
    drop(snap);

    let scope = to_scope(&config.scope);
    let source_path = located
        .chat_storage
        .to_str()
        .ok_or_else(|| fail(1, "source path is not utf-8"))?
        .to_string();
    let prior = read_messages(&index_db).unwrap_or_default();
    let now = now_unix();
    if choose_incremental(args.full, &index_db, &scope, &batch) {
        let job = Incremental {
            dir: &app,
            batch: &batch,
            scope: &scope,
            source_path: Some(source_path.as_str()),
            now_unix: now,
            reply_window_days: config.index.reply_window_days,
        };
        crate::index::sync::incremental_locked(&job, lock).map_err(|err| fail(1, err))?;
    } else {
        let job = Full {
            dir: &app,
            batch: &batch,
            scope: &scope,
            source_path: Some(source_path.as_str()),
            now_unix: now,
        };
        crate::index::sync::stage_locked(&job, lock)
            .map_err(|err| fail(1, err))?
            .publish()
            .map_err(|err| fail(1, err))?;
    }

    let current = read_messages(&index_db).map_err(|err| fail(1, err))?;
    let (added, updated, removed) = diff_messages(&prior, &current);
    let chats = count_chats(&index_db).map_err(|err| fail(1, err))?;
    let warnings = stored_warnings(&index_db)?;
    Ok(Summary {
        chats,
        added,
        updated,
        removed,
        duration_ms: started.elapsed().as_millis(),
        warnings,
    })
}

fn print_summary(summary: &Summary) {
    println!("chats: {}", summary.chats);
    println!("messages added: {}", summary.added);
    println!("messages updated: {}", summary.updated);
    println!("messages removed: {}", summary.removed);
    println!("duration_ms: {}", summary.duration_ms);
    for warning in &summary.warnings {
        println!("warning: {warning}");
    }
    let _ = io::stdout().flush();
}

fn fail(code: i32, message: impl std::fmt::Display) -> Failure {
    Failure {
        code,
        message: message.to_string(),
    }
}

fn locate_failure(err: &LocateError) -> Failure {
    match err {
        LocateError::AccessDenied { path, .. } => access_denied(path, err),
        LocateError::Home(_)
        | LocateError::NotFound { .. }
        | LocateError::OverrideMissing { .. }
        | LocateError::Io { .. } => fail(1, err),
    }
}

fn snapshot_failure(source: &Path, err: &snapshot::Error) -> Failure {
    match err {
        snapshot::Error::Inconsistent { .. } => fail(
            4,
            "the WhatsApp database copy is inconsistent (it was being written); try again in a minute",
        ),
        snapshot::Error::Io(io) if io.kind() == ErrorKind::PermissionDenied => {
            access_denied(source, err)
        }
        snapshot::Error::Io(_) => fail(1, err),
    }
}

fn schema_failure(err: &schema::Error) -> Failure {
    match err {
        schema::Error::MissingRequired(_) => fail(
            3,
            format!(
                "{err}\nRun wa-mcp doctor for details; WhatsApp's database layout is not a known version."
            ),
        ),
        schema::Error::Sqlite(_) => fail(1, err),
    }
}

fn access_denied(path: &Path, err: &impl std::fmt::Display) -> Failure {
    fail(
        2,
        format!(
            "{err}\n{}\nGrant Full Disk Access to your terminal app, then run wa-mcp doctor.",
            path.display()
        ),
    )
}

/// Incremental only when the index is present, the schema version matches, the
/// stored scope equals `scope`, the source max `Z_PK` is at least
/// `meta.high_water_pk`, and `--full` was not passed.
///
/// A lower source max means an older backup or a reused primary key. Incremental
/// would skip that row, so the sync rebuilds.
fn choose_incremental(force_full: bool, index_db: &Path, scope: &Scope, batch: &SyncBatch) -> bool {
    if force_full || !index_db.is_file() {
        return false;
    }
    if schema_version(index_db).as_deref() != Some(SCHEMA_VERSION) {
        return false;
    }
    let Some(stored) = meta_text(index_db, "scope") else {
        return false;
    };
    let Ok(current) = scope_json(scope) else {
        return false;
    };
    if stored != current {
        return false;
    }
    let Some(stored_hw) = meta_text(index_db, "high_water_pk") else {
        return false;
    };
    let Ok(stored_pk) = stored_hw.parse::<i64>() else {
        return false;
    };
    high_water(batch) >= stored_pk
}

fn meta_text(path: &Path, key: &str) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .ok()
}

fn schema_version(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    conn.query_row(
        "SELECT value FROM meta WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    )
    .ok()
}

fn load_config(home: &Path) -> Result<Config, Failure> {
    let path = paths::app_dir_in(home).join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => return Err(fail(1, err)),
    };
    Config::from_toml(&text).map_err(|err| fail(1, err))
}

fn to_scope(scope: &config::Scope) -> Scope {
    Scope {
        mode: match scope.mode {
            config::ScopeMode::All => ScopeMode::All,
            config::ScopeMode::Allowlist => ScopeMode::Allowlist,
        },
        exclude_chats: scope.exclude_chats.clone(),
        exclude_contacts: scope.exclude_contacts.clone(),
        allow_chats: scope.allow_chats.clone(),
    }
}

fn now_unix() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

fn read_messages(path: &Path) -> rusqlite::Result<BTreeMap<i64, StoredMessage>> {
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = conn.prepare("SELECT id, text, kind, deleted FROM message")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            StoredMessage {
                text: row.get(1)?,
                kind: row.get(2)?,
                deleted: row.get(3)?,
            },
        ))
    })?;
    let mut messages = BTreeMap::new();
    for row in rows {
        let (id, message) = row?;
        messages.insert(id, message);
    }
    Ok(messages)
}

fn diff_messages(
    prior: &BTreeMap<i64, StoredMessage>,
    current: &BTreeMap<i64, StoredMessage>,
) -> (i64, i64, i64) {
    let mut added = 0i64;
    let mut updated = 0i64;
    let mut removed = 0i64;
    for (id, message) in current {
        match prior.get(id) {
            None => added += 1,
            Some(previous) if previous != message => updated += 1,
            Some(_) => {}
        }
    }
    for id in prior.keys() {
        if !current.contains_key(id) {
            removed += 1;
        }
    }
    (added, updated, removed)
}

fn count_chats(path: &Path) -> rusqlite::Result<i64> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.query_row("SELECT COUNT(*) FROM chat", [], |row| row.get(0))
}

fn stored_warnings(path: &Path) -> Result<Vec<String>, Failure> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| fail(1, err))?;
    let json: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'warnings'", [], |row| {
            row.get(0)
        })
        .map_err(|err| fail(1, err))?;
    serde_json::from_str(&json).map_err(|err| fail(1, err))
}

#[cfg(test)]
mod interval {
    use super::{DEFAULT_EVERY, parse_every};
    use std::time::Duration;

    #[test]
    fn default_watch_interval_is_fifteen_minutes() {
        let every = parse_every(DEFAULT_EVERY).expect("default interval");
        assert_eq!(every, Duration::from_secs(15 * 60));
    }
}
