//! `wame status` and `wame status --json`.
//!
//! Oracles come from the fixture database and the stored index meta, not from
//! the status command's helpers.

#[allow(dead_code)]
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use rusqlite::{Connection, OpenFlags};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;
use support::fixture::{Options, build};
use tempfile::TempDir;
use time::{OffsetDateTime, UtcOffset};

const NOT_BUILT: &str = "The index has not been built yet. Run: wame sync";
const OLD_INDEX: &str = "The index format is older than this version. Run: wame sync --full";
const READ_FAILED: &str = "The index could not be read. Run: wame sync";
/// Seconds from the Unix epoch to the Cocoa epoch, both UTC.
const COCOA_UNIX_OFFSET: f64 = 978_307_200.0;

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

#[test]
fn missing_index_exits_with_not_built() {
    let home = TempDir::new().expect("home");
    for args in [vec!["status"], vec!["status", "--json"]] {
        let ran = run(home.path(), &args);
        assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
        assert_eq!(ran.stderr.trim(), NOT_BUILT);
        assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
    }
    // status writes nothing: it must not even create the app dir.
    assert!(!wame::cli::paths::app_dir_in(home.path()).exists());
}

#[test]
fn empty_index_exits_with_not_built() {
    let home = TempDir::new().expect("home");
    let dir = wame::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    fs::write(dir.join("index.db"), b"").expect("empty index");

    for args in [vec!["status"], vec!["status", "--json"]] {
        let ran = run(home.path(), &args);
        assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
        assert_eq!(ran.stderr.trim(), NOT_BUILT);
        assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
    }
}

#[test]
fn unreadable_index_metadata_exits_with_read_failed() {
    let home = TempDir::new().expect("home");
    let app = wame::cli::paths::app_dir_in(home.path());
    fs::create_dir_all(app.parent().expect("Application Support")).expect("parents");
    fs::write(&app, b"not a directory").expect("app dir as a file");

    for args in [vec!["status"], vec!["status", "--json"]] {
        let ran = run(home.path(), &args);
        assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
        assert_eq!(ran.stderr, format!("{READ_FAILED}\n"));
        assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
    }
}

#[test]
fn human_status_after_full_sync_matches_the_fixture() {
    let indexed = synced(4);
    let span = source_span(&indexed.database);
    let stored = last_sync_unix(indexed.home());
    let before = unix_now();
    let ran = run(indexed.home(), &["status"]);
    let after = unix_now();

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let lines: Vec<&str> = ran.stdout.lines().collect();
    assert_eq!(lines.len(), 5, "stdout:\n{}", ran.stdout);

    let (stamp, age) = split_last_sync(lines[0]);
    assert_eq!(stamp, iso(stored));
    assert!(
        ages_in(stored, before, after).contains(age),
        "age {age:?} is outside {}..={}s of the stored sync",
        before.saturating_sub(stored),
        after.saturating_sub(stored)
    );
    assert_eq!(lines[1], format!("newest message: {}", iso(span.newest)));
    assert_eq!(lines[2], format!("oldest message: {}", iso(span.oldest)));
    assert_eq!(lines[3], format!("chats: {}", span.chats));
    assert_eq!(lines[4], format!("messages: {}", span.messages));
    assert!(
        !ran.stdout.contains("reunión") && !ran.stdout.contains("foto"),
        "status printed message text:\n{}",
        ran.stdout
    );
}

#[test]
fn age_is_bucketed_from_index_age_seconds() {
    let indexed = synced(1);
    let cases = [
        (30_i64, "just now"),
        (90, "1 min ago"),
        (12 * 60 + 30, "12 min ago"),
        (5 * 3_600 + 100, "5 h ago"),
        (3 * 86_400 + 100, "3 d ago"),
    ];
    for (offset, label) in cases {
        let stored = unix_now().saturating_sub(offset);
        set_last_sync(indexed.home(), stored);
        let ran = run(indexed.home(), &["status"]);
        assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
        let line = ran.stdout.lines().next().expect("last sync line");
        let (stamp, age) = split_last_sync(line);
        assert_eq!(stamp, iso(stored), "stdout:\n{}", ran.stdout);
        assert_eq!(age, label, "stdout:\n{}", ran.stdout);
    }
}

#[test]
fn status_json_matches_sync_status() {
    let indexed = synced(4);
    let span = source_span(&indexed.database);
    let stored = last_sync_unix(indexed.home());
    let before = unix_now();
    let ran = run(indexed.home(), &["status", "--json"]);
    let after = unix_now();

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let line = single_line(&ran.stdout);
    let parsed: Value = serde_json::from_str(line).expect("json");

    let template = wame::mcp::types::SyncStatus {
        last_sync_at: None,
        newest_message_at: None,
        oldest_message_at: None,
        chats: 0,
        messages: 0,
        index_age_seconds: 0,
        warnings: Vec::new(),
    };
    let template_value = serde_json::to_value(&template).expect("template");
    let expected_keys: BTreeSet<_> = template_value
        .as_object()
        .expect("object")
        .keys()
        .cloned()
        .collect();
    let actual_keys: BTreeSet<_> = object_key_order(line).into_iter().collect();
    assert_eq!(actual_keys, expected_keys);

    let wire = serde_json::to_string(&template).expect("wire");
    assert_eq!(object_key_order(line), object_key_order(&wire));

    assert_eq!(parsed["last_sync_at"], iso(stored));
    assert_eq!(parsed["newest_message_at"], iso(span.newest));
    assert_eq!(parsed["oldest_message_at"], iso(span.oldest));
    assert_eq!(parsed["chats"], span.chats);
    assert_eq!(parsed["messages"], span.messages);
    assert_eq!(parsed["warnings"], serde_json::json!([]));
    let age = parsed["index_age_seconds"].as_i64().expect("age");
    let low = before.saturating_sub(stored);
    let high = after.saturating_sub(stored);
    assert!(
        (low..=high).contains(&age),
        "index_age_seconds {age} is outside {low}..={high}"
    );

    let mut redacted = parsed;
    for key in ["last_sync_at", "newest_message_at", "oldest_message_at"] {
        if redacted[key].is_string() {
            redacted[key] = serde_json::json!("TS");
        }
    }
    redacted["index_age_seconds"] = serde_json::json!(0);
    insta::assert_json_snapshot!("status_json", redacted);
}

#[test]
fn older_schema_exits_with_old_index() {
    let indexed = synced(1);
    let index = wame::cli::paths::app_dir_in(indexed.home()).join("index.db");
    {
        let conn = Connection::open(&index).expect("index");
        let changed = conn
            .execute(
                "UPDATE meta SET value = '9' WHERE key = 'schema_version'",
                [],
            )
            .expect("schema version");
        assert_eq!(changed, 1);
    }

    for args in [vec!["status"], vec!["status", "--json"]] {
        let ran = run(indexed.home(), &args);
        assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
        assert_eq!(ran.stderr.trim(), OLD_INDEX);
        assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
    }
}

#[test]
fn missing_message_span_prints_dashes() {
    let indexed = synced(0);
    let ran = run(indexed.home(), &["status"]);
    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    let lines: Vec<&str> = ran.stdout.lines().collect();
    assert_eq!(lines.len(), 5, "stdout:\n{}", ran.stdout);
    assert_eq!(lines[1], "newest message: -");
    assert_eq!(lines[2], "oldest message: -");
    assert_eq!(lines[4], "messages: 0");
}

#[test]
fn stored_warnings_print_one_line_each() {
    let indexed = synced(1);
    store_warnings(
        indexed.home(),
        &["first stored warning", "second stored warning"],
    );

    let human = run(indexed.home(), &["status"]);
    assert_eq!(human.code, 0, "stderr:\n{}", human.stderr);
    let lines: Vec<&str> = human.stdout.lines().collect();
    assert_eq!(
        &lines[lines.len() - 2..],
        [
            "warning: first stored warning",
            "warning: second stored warning"
        ]
    );

    let json = run(indexed.home(), &["status", "--json"]);
    assert_eq!(json.code, 0, "stderr:\n{}", json.stderr);
    let parsed: Value = serde_json::from_str(single_line(&json.stdout)).expect("json");
    assert_eq!(
        parsed["warnings"],
        serde_json::json!(["first stored warning", "second stored warning"])
    );
}

struct Indexed {
    _source: TempDir,
    home: TempDir,
    database: std::path::PathBuf,
}

impl Indexed {
    fn home(&self) -> &Path {
        self.home.path()
    }
}

struct Span {
    chats: i64,
    messages: i64,
    oldest: i64,
    newest: i64,
}

fn synced(messages: u64) -> Indexed {
    let source = TempDir::new().expect("source");
    let home = TempDir::new().expect("home");
    let fixture = build(
        source.path(),
        &Options {
            messages,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    install_preferences(home.path(), &fixture.preferences);
    point_source(home.path(), &fixture.chat_storage);
    let ran = run(home.path(), &["sync", "--full"]);
    assert_eq!(
        ran.code, 0,
        "sync stderr:\n{}\nstdout:\n{}",
        ran.stderr, ran.stdout
    );
    Indexed {
        database: fixture.chat_storage,
        _source: source,
        home,
    }
}

fn source_span(database: &Path) -> Span {
    let conn =
        Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("source db");
    let chats: i64 = conn
        .query_row("SELECT COUNT(*) FROM \"ZWACHATSESSION\"", [], |row| {
            row.get(0)
        })
        .expect("chat count");
    let (messages, oldest, newest): (i64, Option<f64>, Option<f64>) = conn
        .query_row(
            "SELECT COUNT(*), MIN(\"ZMESSAGEDATE\"), MAX(\"ZMESSAGEDATE\") FROM \"ZWAMESSAGE\"",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("message span");
    let oldest = cocoa_to_unix(oldest.expect("oldest cocoa"));
    let newest = cocoa_to_unix(newest.expect("newest cocoa"));
    Span {
        chats,
        messages,
        oldest,
        newest,
    }
}

fn last_sync_unix(home: &Path) -> i64 {
    let raw: String = meta(home, "last_sync_unix");
    raw.parse().expect("last_sync_unix")
}

fn set_last_sync(home: &Path, unix: i64) {
    let index = wame::cli::paths::app_dir_in(home).join("index.db");
    let conn = Connection::open(&index).expect("index");
    let changed = conn
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = 'last_sync_unix'",
            [unix.to_string()],
        )
        .expect("update last sync");
    assert_eq!(changed, 1);
}

fn store_warnings(home: &Path, warnings: &[&str]) {
    let index = wame::cli::paths::app_dir_in(home).join("index.db");
    let conn = Connection::open(&index).expect("index");
    let json = serde_json::to_string(&warnings).expect("warnings");
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('warnings', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [json],
    )
    .expect("store warnings");
}

fn meta(home: &Path, key: &str) -> String {
    let index = wame::cli::paths::app_dir_in(home).join("index.db");
    let conn =
        Connection::open_with_flags(&index, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("index");
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .expect("meta")
}

fn cocoa_to_unix(cocoa: f64) -> i64 {
    (cocoa + COCOA_UNIX_OFFSET) as i64
}

fn iso(ts: i64) -> String {
    let utc = OffsetDateTime::from_unix_timestamp(ts).expect("timestamp");
    let offset = UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC);
    let local = utc.checked_to_offset(offset).expect("local offset");
    let sign = if offset.is_negative() { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        local.year(),
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute(),
        local.second(),
        offset.whole_hours().unsigned_abs(),
        offset.minutes_past_hour().unsigned_abs(),
    )
}

fn age_label(secs: i64) -> String {
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3_600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3_600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

fn ages_in(stored: i64, before: i64, after: i64) -> BTreeSet<String> {
    let start = before.saturating_sub(stored);
    let end = after.saturating_sub(stored);
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let mut labels = BTreeSet::new();
    let mut secs = start;
    loop {
        labels.insert(age_label(secs));
        if secs == end {
            break;
        }
        secs = secs.saturating_add(1);
    }
    labels
}

fn split_last_sync(line: &str) -> (&str, &str) {
    let rest = line
        .strip_prefix("last sync: ")
        .unwrap_or_else(|| panic!("last sync line: {line}"));
    let (stamp, age) = rest
        .rsplit_once(" (")
        .unwrap_or_else(|| panic!("age suffix: {line}"));
    let age = age
        .strip_suffix(')')
        .unwrap_or_else(|| panic!("age paren: {line}"));
    (stamp, age)
}

fn single_line(stdout: &str) -> &str {
    let mut lines = stdout.lines();
    let line = lines.next().expect("a JSON line");
    assert!(lines.next().is_none(), "extra stdout:\n{stdout}");
    assert!(stdout.ends_with('\n'), "JSON line has no trailing newline");
    line
}

fn object_key_order(json: &str) -> Vec<String> {
    struct KeyOrder;

    impl<'de> Visitor<'de> for KeyOrder {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            while let Some(key) = access.next_key()? {
                let _value: Value = access.next_value()?;
                keys.push(key);
            }
            Ok(keys)
        }
    }

    let mut deserializer = serde_json::Deserializer::from_str(json);
    deserializer
        .deserialize_map(KeyOrder)
        .expect("one JSON object")
}

fn install_preferences(home: &Path, plist: &Path) {
    let dest = home
        .join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("Library")
        .join("Preferences")
        .join("group.net.whatsapp.WhatsApp.shared.plist");
    fs::create_dir_all(dest.parent().expect("preferences parent")).expect("preferences dir");
    fs::copy(plist, &dest).expect("copy plist");
}

fn point_source(home: &Path, database: &Path) {
    let dir = wame::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    fs::write(
        dir.join("config.toml"),
        format!("[source]\npath = {path}\n"),
    )
    .expect("config");
}

fn toml_basic_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

fn run(home: &Path, args: &[&str]) -> Ran {
    let mut cmd = Command::cargo_bin("wame").expect("wame binary");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.env("WAME_TEST", "1");
    let output = cmd.output().expect("run wame");
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}
