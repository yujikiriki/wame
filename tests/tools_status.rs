//! `get_sync_status` and serve's startup child sync (FR-022, FR-026, FR-029, FR-039).
//!
//! Child-sync cases run `wa-mcp serve` with `HOME` pointed at a temp directory.
//! They never touch this machine's real WhatsApp, Claude, or wa-mcp paths.

#[allow(dead_code)]
mod support;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use assert_cmd::cargo::cargo_bin;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use support::fixture::{Options, build};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use wa_mcp::index::open_writer;
use wa_mcp::mcp::page::Limits;
use wa_mcp::mcp::server::Server;
use wa_mcp::mcp::types::GetSyncStatusParams;

const SECRET: &str = "ZWAMESSAGE-SECRET-9f3c";
const MARKER: &str = "PRE-SYNC-MARKER";
const EXCLUDED_CHAT: &str = "EXCLUDED-CHAT-scope-9f3c";
const NOT_BUILT: &str = "The index has not been built yet. Run: wa-mcp sync";
const OLD_INDEX: &str = "The index format is older than this version. Run: wa-mcp sync --full";
const BAD_TIME: &str = "A stored message time could not be formatted. Run: wa-mcp sync --full";
const BAD_SYNC_TIME: &str = "The stored sync time is not usable. Run: wa-mcp sync --full";
const BAD_WARNINGS: &str = "The stored warnings are not usable. Run: wa-mcp sync --full";
const STALE_UNREADABLE: &str = "The index is stale without access to WhatsApp's files.";
const EXIT_PREFIX: &str = "sync exited with status ";
const FRAME_WAIT: Duration = Duration::from_secs(15);
const CHILD_WAIT: Duration = Duration::from_secs(20);
const QUIET_WAIT: Duration = Duration::from_secs(8);

struct Seed {
    synced: i64,
    oldest: i64,
    newest: i64,
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    lines: std::sync::mpsc::Receiver<std::io::Result<String>>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<String>>,
    stdout_frames: Vec<String>,
    next_id: i64,
}

struct ModeGuard {
    path: PathBuf,
}

impl Drop for ModeGuard {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
    }
}

fn wide_limits() -> Limits {
    Limits {
        max_messages_per_call: 200,
        max_chars_per_call: 40_000,
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

fn open_db(seed: impl FnOnce(&Connection)) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("index.db");
    let conn = open_writer(&path).expect("index");
    seed(&conn);
    drop(conn);
    (dir, path)
}

fn server_at(dir: &Path, index: &Path, label: &str) -> Server {
    let audit = dir.join(format!("audit-{label}.jsonl"));
    let file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(&audit)
        .expect("audit file");
    Server::new(index, wide_limits(), file, false)
}

fn payload(result: &CallToolResult) -> (bool, Value) {
    assert_eq!(result.content.len(), 1, "the JSON is sent once");
    assert!(result.structured_content.is_none());
    let text = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .map(|text| text.text.as_str())
        .expect("text content");
    let value = if result.is_error == Some(true) {
        Value::String(text.to_string())
    } else {
        serde_json::from_str(text).expect("json")
    };
    (result.is_error == Some(true), value)
}

fn error_text(result: &CallToolResult) -> String {
    let (is_error, value) = payload(result);
    assert!(is_error);
    value.as_str().expect("error text").to_string()
}

async fn sync_status(server: &Server) -> (bool, Value) {
    payload(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    )
}

fn insert_chat(conn: &Connection) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind) VALUES (1, 'marker@s.whatsapp.net', ?1, 'direct')",
        [MARKER],
    )
    .expect("chat");
}

fn insert_message(conn: &Connection, id: i64, ts: i64) {
    conn.execute(
        "INSERT INTO message (id, chat_id, ts, sender_jid, outgoing, kind, text, deleted) \
         VALUES (?1, 1, ?2, NULL, 1, 'text', ?3, 0)",
        (id, ts, SECRET),
    )
    .expect("message");
}

fn insert_meta(conn: &Connection, key: &str, value: &str) {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)",
        (key, value),
    )
    .expect("meta");
}

fn seed_index(home: &Path, seed: &Seed, warnings: &[&str]) -> PathBuf {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let index = dir.join("index.db");
    let conn = open_writer(&index).expect("index");
    insert_chat(&conn);
    insert_message(&conn, 1, seed.oldest);
    if seed.newest != seed.oldest {
        insert_message(&conn, 2, seed.newest);
    }
    insert_meta(&conn, "last_sync_unix", &seed.synced.to_string());
    let encoded = serde_json::to_string(warnings).expect("warnings");
    insert_meta(&conn, "warnings", &encoded);
    drop(conn);
    index
}

fn write_config(home: &Path, source: Option<&Path>, stale_after_minutes: u32) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let mut text = format!("[index]\nstale_after_minutes = {stale_after_minutes}\n");
    if let Some(source) = source {
        text.push_str("\n[source]\npath = ");
        text.push_str(&toml_basic_string(&source.display().to_string()));
        text.push('\n');
    }
    fs::write(dir.join("config.toml"), text).expect("config");
}

fn toml_basic_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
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

fn first_known_database(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("ChatStorage.sqlite")
}

fn unix_of(stamp: &str) -> i64 {
    OffsetDateTime::parse(stamp, &Rfc3339)
        .unwrap_or_else(|err| panic!("{stamp} is not RFC3339: {err}"))
        .unix_timestamp()
}

fn warnings_of(body: &Value) -> Vec<String> {
    body["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .map(|warning| warning.as_str().expect("warning text").to_string())
        .collect()
}

fn exit_code(warnings: &[String]) -> Option<i64> {
    warnings.iter().find_map(|warning| {
        warning
            .strip_prefix(EXIT_PREFIX)
            .and_then(|rest| rest.parse().ok())
    })
}

fn assert_no_home_path(text: &str, home: &Path) {
    let home = home.display().to_string();
    assert!(!text.contains(&home), "{text}");
}

impl Session {
    fn spawn(home: &Path) -> Self {
        let mut child = Command::new(cargo_bin("wa-mcp"))
            .arg("serve")
            .env("HOME", home)
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn wa-mcp serve");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, lines) = std::sync::mpsc::channel();
        let stdout_thread = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let buf = Arc::clone(&stderr_buf);
        let stderr_thread = thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut chunk = [0_u8; 1024];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let text = String::from_utf8_lossy(&chunk[..n]);
                        buf.lock()
                            .unwrap_or_else(|err| err.into_inner())
                            .push_str(&text);
                    }
                }
            }
        });
        let mut session = Self {
            child,
            stdin,
            lines,
            stdout_thread: Some(stdout_thread),
            stderr_thread: Some(stderr_thread),
            stderr_buf,
            stdout_frames: Vec::new(),
            next_id: 1,
        };
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": session.next_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "tools-status", "version": "0"}
            }
        }));
        let initialized = session.recv();
        assert!(initialized.get("error").is_none(), "{initialized}");
        session.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        session
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").expect("write frame");
        self.stdin.flush().expect("flush frame");
        if message.get("id").is_some() {
            self.next_id += 1;
        }
    }

    fn recv(&mut self) -> Value {
        let line = self
            .lines
            .recv_timeout(FRAME_WAIT)
            .expect("frame")
            .expect("read frame");
        let value: Value = serde_json::from_str(line.trim_end()).expect("json-rpc frame");
        assert!(value.get("jsonrpc").is_some(), "{line}");
        assert!(
            !line.contains("messages added:"),
            "child sync wrote on serve stdout: {line}"
        );
        self.stdout_frames.push(line);
        value
    }

    fn call_status(&mut self) -> (bool, Value) {
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": "get_sync_status", "arguments": {}}
        }));
        let frame = self.recv();
        assert_eq!(frame["id"], id, "{frame}");
        assert!(frame.get("error").is_none(), "{frame}");
        let result = &frame["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .expect("tool text")
            .to_string();
        assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return (true, Value::String(text));
        }
        (false, serde_json::from_str(&text).expect("status json"))
    }

    fn stderr(&self) -> String {
        self.stderr_buf
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.stdin.flush());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

fn index_bytes(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read index")
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < limit {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    done()
}

#[tokio::test(flavor = "current_thread")]
async fn get_sync_status_reports_span_age_and_stored_warning_order() {
    let synced = 1_700_000_000;
    let oldest = 1_700_000_100;
    let newest = 1_700_000_500;
    let stored = ["zebra warning", "alpha warning"];
    let (dir, index) = open_db(|conn| {
        insert_chat(conn);
        insert_message(conn, 1, oldest);
        insert_message(conn, 2, newest);
        insert_meta(conn, "last_sync_unix", &synced.to_string());
        insert_meta(
            conn,
            "warnings",
            &serde_json::to_string(&stored).expect("warnings"),
        );
        insert_meta(
            conn,
            "scope",
            &format!(
                r#"{{"mode":"all","exclude_chats":["{EXCLUDED_CHAT}"],"exclude_contacts":[],"allow_chats":[]}}"#
            ),
        );
    });
    let server = server_at(dir.path(), &index, "span");
    let before = unix_now();
    let (is_error, body) = sync_status(&server).await;
    let after = unix_now();
    assert!(!is_error, "{body}");
    assert_eq!(
        unix_of(body["last_sync_at"].as_str().expect("last")),
        synced
    );
    assert_eq!(
        unix_of(body["oldest_message_at"].as_str().expect("oldest")),
        oldest
    );
    assert_eq!(
        unix_of(body["newest_message_at"].as_str().expect("newest")),
        newest
    );
    assert_eq!(body["chats"], 1);
    assert_eq!(body["messages"], 2);
    let age = body["index_age_seconds"].as_i64().expect("age");
    assert!(age >= before.saturating_sub(synced).max(0), "{age}");
    assert!(age <= after.saturating_sub(synced).max(0), "{age}");
    assert_eq!(
        warnings_of(&body),
        stored
            .iter()
            .map(|warning| (*warning).to_string())
            .collect::<Vec<_>>()
    );
    let rendered = body.to_string();
    assert!(!rendered.contains(SECRET), "{body}");
    assert!(!rendered.contains(MARKER), "{body}");
    assert!(!rendered.contains(EXCLUDED_CHAT), "{body}");
}

#[tokio::test(flavor = "current_thread")]
async fn missing_last_sync_is_the_not_built_error() {
    let (dir, index) = open_db(|conn| {
        insert_chat(conn);
        insert_message(conn, 1, 1_700_000_100);
    });
    let server = server_at(dir.path(), &index, "empty");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, NOT_BUILT);
    assert!(!text.contains(&index.display().to_string()));
}

#[tokio::test(flavor = "current_thread")]
async fn status_errors_omit_paths_and_raw_stored_values() {
    let (dir, index) = open_db(|conn| {
        insert_meta(conn, "last_sync_unix", "nope");
    });
    let server = server_at(dir.path(), &index, "bad-sync");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, BAD_SYNC_TIME);
    assert!(!text.contains("nope"));
    assert!(!text.contains(&index.display().to_string()));

    let (dir, index) = open_db(|conn| {
        insert_meta(conn, "last_sync_unix", "1700000000");
        insert_meta(conn, "warnings", "not-json");
    });
    let server = server_at(dir.path(), &index, "bad-warnings");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, BAD_WARNINGS);
    assert!(!text.contains("not-json"));
    assert!(!text.contains(&dir.path().display().to_string()));

    let (dir, index) = open_db(|conn| {
        insert_chat(conn);
        insert_message(conn, 1, i64::MAX);
        insert_meta(conn, "last_sync_unix", "1700000000");
    });
    let server = server_at(dir.path(), &index, "bad-time");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, BAD_TIME);
    assert!(!text.contains(&index.display().to_string()));

    let missing = dir.path().join("absent.db");
    let server = server_at(dir.path(), &missing, "absent");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, NOT_BUILT);
    assert!(!text.contains("absent.db"));

    let (dir, index) = open_db(|conn| {
        conn.execute(
            "UPDATE meta SET value = '0' WHERE key = 'schema_version'",
            [],
        )
        .expect("schema");
    });
    let server = server_at(dir.path(), &index, "old");
    let text = error_text(
        &server
            .get_sync_status(Parameters(GetSyncStatusParams {}))
            .await,
    );
    assert_eq!(text, OLD_INDEX);
    assert!(!text.contains(&index.display().to_string()));
}

#[tokio::test(flavor = "current_thread")]
async fn audit_records_get_sync_status_without_message_text() {
    let (dir, index) = open_db(|conn| {
        insert_chat(conn);
        insert_message(conn, 1, 1_700_000_100);
        insert_meta(conn, "last_sync_unix", "1700000000");
        insert_meta(conn, "warnings", r#"["unknown scope name: kept"]"#);
    });
    let audit = dir.path().join("audit-audit.jsonl");
    let file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(&audit)
        .expect("audit");
    let server = Server::new(&index, wide_limits(), file, false);
    let (is_error, body) = sync_status(&server).await;
    assert!(!is_error, "{body}");
    assert_eq!(
        warnings_of(&body),
        vec!["unknown scope name: kept".to_string()]
    );
    let raw = fs::read_to_string(&audit).expect("audit");
    assert!(!raw.contains(SECRET), "{raw}");
    assert!(!raw.contains(MARKER), "{raw}");
    let lines: Vec<Value> = raw
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("audit json"))
        .collect();
    assert_eq!(lines.len(), 1, "{raw}");
    assert_eq!(lines[0]["tool"], "get_sync_status");
    assert_eq!(lines[0]["args"], json!({}));
    assert_eq!(lines[0]["count"], 1);
    assert!(
        lines[0]["ts"].as_str().is_some_and(|ts| ts.contains('T')),
        "{lines:?}"
    );
}

#[test]
fn stale_readable_source_replaces_the_index() {
    let home = TempDir::new().expect("home");
    let source = TempDir::new().expect("fixture");
    let fixture = build(
        source.path(),
        &Options {
            messages: 4,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    install_preferences(home.path(), &fixture.preferences);
    let seed = Seed {
        synced: unix_now() - 3_600,
        oldest: 1_700_000_100,
        newest: 1_700_000_100,
    };
    let index = seed_index(home.path(), &seed, &["unknown scope name: kept"]);
    write_config(home.path(), Some(&fixture.chat_storage), 10);
    let before = index_bytes(&index);
    let started = unix_now();

    let mut session = Session::spawn(home.path());
    let replaced = wait_until(CHILD_WAIT, || index_bytes(&index) != before);
    assert!(
        replaced,
        "stale index was not replaced\nstderr:\n{}",
        session.stderr()
    );
    let (is_error, body) = session.call_status();
    assert!(!is_error, "{body}\nstderr:\n{}", session.stderr());
    let synced = unix_of(body["last_sync_at"].as_str().expect("last sync"));
    assert!(
        synced >= started,
        "last sync stayed at the old time: {body}"
    );
    assert!(exit_code(&warnings_of(&body)).is_none(), "{body}");
    assert_no_home_path(&body.to_string(), home.path());
    let names = chat_names(&index);
    assert!(
        !names.iter().any(|name| name == MARKER),
        "old index survived: {names:?}"
    );
    assert!(!names.is_empty(), "sync published no chats");
}

#[test]
fn failing_child_is_reported_and_the_old_index_stays() {
    let home = TempDir::new().expect("home");
    let bad = home.path().join("not-a-database.sqlite");
    fs::write(&bad, b"not sqlite\n").expect("bad source");
    let seed = Seed {
        synced: unix_now() - 3_600,
        oldest: 1_700_000_100,
        newest: 1_700_000_500,
    };
    let index = seed_index(home.path(), &seed, &["unknown scope name: kept"]);
    write_config(home.path(), Some(&bad), 10);
    let before = index_bytes(&index);

    let mut session = Session::spawn(home.path());
    let mut reported = None;
    let saw = wait_until(CHILD_WAIT, || {
        let (is_error, body) = session.call_status();
        if is_error {
            return false;
        }
        reported = exit_code(&warnings_of(&body));
        reported.is_some()
    });
    assert!(saw, "no child exit warning\nstderr:\n{}", session.stderr());
    let code = reported.expect("code");
    assert!(code > 0, "{code}");
    assert_eq!(index_bytes(&index), before);
    let (is_error, body) = session.call_status();
    assert!(!is_error, "{body}");
    assert_eq!(
        unix_of(body["last_sync_at"].as_str().expect("last")),
        seed.synced
    );
    assert_eq!(body["chats"], 1);
    assert_eq!(body["messages"], 2);
    let warnings = warnings_of(&body);
    let stored = warnings
        .iter()
        .position(|warning| warning == "unknown scope name: kept")
        .expect("stored warning");
    let exited = warnings
        .iter()
        .position(|warning| warning.starts_with(EXIT_PREFIX))
        .expect("exit warning");
    assert!(stored < exited, "{warnings:?}");
    let rendered = body.to_string();
    assert_no_home_path(&rendered, home.path());
    assert!(!rendered.contains("not sqlite"), "{body}");
    assert!(!rendered.contains(SECRET), "{body}");
}

#[test]
fn unreadable_source_reports_age_and_does_not_spawn() {
    let home = TempDir::new().expect("home");
    let blocked = first_known_database(home.path());
    fs::create_dir_all(blocked.parent().expect("parent")).expect("dirs");
    fs::write(&blocked, b"unread\n").expect("source");
    let _guard = ModeGuard {
        path: blocked.clone(),
    };
    let mut permissions = fs::metadata(&blocked).expect("metadata").permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&blocked, permissions).expect("mode");

    let seed = Seed {
        synced: unix_now() - 3_600,
        oldest: 1_700_000_100,
        newest: 1_700_000_100,
    };
    let index = seed_index(home.path(), &seed, &[]);
    write_config(home.path(), None, 10);
    let before = index_bytes(&index);
    let mut session = Session::spawn(home.path());
    thread::sleep(QUIET_WAIT);
    assert_eq!(index_bytes(&index), before, "a child published a new index");
    let before_call = unix_now();
    let (is_error, body) = session.call_status();
    let after_call = unix_now();
    assert!(!is_error, "{body}\nstderr:\n{}", session.stderr());
    assert_eq!(
        unix_of(body["last_sync_at"].as_str().expect("last")),
        seed.synced
    );
    let age = body["index_age_seconds"].as_i64().expect("age");
    assert!(
        age >= before_call.saturating_sub(seed.synced).max(0),
        "{age}"
    );
    assert!(
        age <= after_call.saturating_sub(seed.synced).max(0),
        "{age}"
    );
    assert!(
        warnings_of(&body)
            .iter()
            .any(|warning| warning == STALE_UNREADABLE)
    );
    assert!(exit_code(&warnings_of(&body)).is_none(), "{body}");
    assert_no_home_path(&body.to_string(), home.path());
    assert!(!body.to_string().contains(SECRET), "{body}");
}

#[test]
fn index_younger_than_the_configured_threshold_is_left_alone() {
    let home = TempDir::new().expect("home");
    let source = TempDir::new().expect("fixture");
    let fixture = build(
        source.path(),
        &Options {
            messages: 2,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    install_preferences(home.path(), &fixture.preferences);
    let seed = Seed {
        synced: unix_now() - 3_600,
        oldest: 1_700_000_100,
        newest: 1_700_000_100,
    };
    let index = seed_index(home.path(), &seed, &[]);
    write_config(home.path(), Some(&fixture.chat_storage), 100_000);
    let before = index_bytes(&index);
    let mut session = Session::spawn(home.path());
    thread::sleep(QUIET_WAIT);
    assert_eq!(
        index_bytes(&index),
        before,
        "serve spawned sync under the threshold\nstderr:\n{}",
        session.stderr()
    );
    let (is_error, body) = session.call_status();
    assert!(!is_error, "{body}");
    assert_eq!(
        unix_of(body["last_sync_at"].as_str().expect("last")),
        seed.synced
    );
    assert!(exit_code(&warnings_of(&body)).is_none(), "{body}");
    assert!(
        !warnings_of(&body)
            .iter()
            .any(|warning| warning == STALE_UNREADABLE),
        "{body}"
    );
}

fn chat_names(index: &Path) -> Vec<String> {
    let conn = Connection::open_with_flags(index, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open");
    let mut stmt = conn.prepare("SELECT name FROM chat").expect("prepare");
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query");
    let mut names: Vec<String> = names.map(|name| name.expect("name")).collect();
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}
