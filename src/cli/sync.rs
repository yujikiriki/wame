//! `wa-mcp sync` without `--watch`.
//!
//! Locate the source, take `index.lock`, snapshot, run the schema guard, decode,
//! and sync. Incremental when an index exists, its `schema_version` matches, and
//! `meta.scope` equals the current scope. `--full`, a missing index, a different
//! schema version, or a missing or different scope is a full rebuild.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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
    match execute(&home, &args) {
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

fn execute(home: &Path, args: &Args) -> Result<Summary, Failure> {
    if args.watch {
        let every = args.every.as_deref().unwrap_or("15m");
        return Err(fail(
            1,
            format!("sync --watch (every {every}) is not implemented"),
        ));
    }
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
