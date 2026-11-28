//! `sync` and `serve` with network denied, and the read-only file checks.
//!
//! The sandbox is `(deny network*)`. `serve` must leave `index.db` unchanged
//! and must not open a writer. The app directory is mode `0700` and every file
//! under it is mode `0600`. Stdout is protocol frames, the audit log has no
//! result text, and tool errors name no path outside the app directory.

#[allow(dead_code)]
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin;
use serde_json::{Value, json};
use support::fixture::{Options, build};
use tempfile::TempDir;

const QUERY: &str = "mensaje";
const FRAME_WAIT: Duration = Duration::from_secs(15);
const EXIT_WAIT: Duration = Duration::from_secs(15);
/// SQLite's write-ahead log header. A file of this size has no page frames.
const WAL_HEADER_LEN: usize = 32;
const PROFILE: &str = "(version 1)\n(allow default)\n(deny network*)\n";
const DENIAL_MARKERS: [&str; 5] = [
    "deny network",
    "network-outbound",
    "network-inbound",
    "network-bind",
    "Sandbox:",
];

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Prepared {
    _source: TempDir,
    home: TempDir,
    outside: Vec<String>,
}

#[derive(Clone)]
struct Tool {
    name: String,
    schema: Value,
}

struct Found {
    chat_id: Option<i64>,
    message_id: Option<i64>,
    sensitive: BTreeSet<String>,
}

struct IndexSnapshot {
    db: Vec<u8>,
    lock: Option<Vec<u8>>,
    wal: Option<Vec<u8>>,
}

struct ServeRun {
    code: Option<i32>,
    frames: Vec<String>,
    stderr: String,
    calls: Vec<String>,
    sensitive: BTreeSet<String>,
    sent_args: String,
    probe_error: String,
}

struct Session {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Option<std::sync::mpsc::Receiver<io::Result<String>>>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<String>>,
}

struct Finished {
    code: Option<i32>,
    extra_stdout: Vec<String>,
    stderr: String,
}

#[test]
fn sync_and_serve_under_denied_network_stay_read_only() {
    let prepared = prepare();
    let home = prepared.home.path();
    let app = wa_mcp::cli::paths::app_dir_in(home);
    let profile = write_profile(home);
    loosen_dir(&app);

    let synced = run_sync(home, &profile);
    assert_eq!(
        synced.code, 0,
        "sandboxed sync failed\nstdout:\n{}\nstderr:\n{}",
        synced.stdout, synced.stderr
    );
    assert_no_denial("sync stdout", &synced.stdout);
    assert_no_denial("sync stderr", &synced.stderr);
    assert!(
        summary_value(&synced.stdout, "chats:") > 0,
        "sync indexed no chats:\n{}",
        synced.stdout
    );
    assert!(
        summary_value(&synced.stdout, "messages added:") > 0,
        "sync indexed no messages:\n{}",
        synced.stdout
    );
    assert_app_modes(&app);
    let before = snapshot_index(&app);

    let serve = exercise_serve(home, &profile);
    assert_eq!(
        serve.code,
        Some(0),
        "sandboxed serve failed\nstderr:\n{}\nframes:\n{:?}",
        serve.stderr,
        serve.frames
    );
    assert_no_denial("serve stdout", &serve.frames.concat());
    assert_no_denial("serve stderr", &serve.stderr);
    assert_only_frames(&serve.frames);
    assert_serve_created_no_writer(&app, &before);
    assert_app_modes(&app);
    assert_audit(&app, &serve);
    assert_no_outside_path("tool error", &serve.probe_error, &prepared.outside, &app);
    assert_no_outside_path("serve stderr", &serve.stderr, &prepared.outside, &app);
}

fn prepare() -> Prepared {
    let source = TempDir::new().expect("fixture dir");
    let fixture = build(
        source.path(),
        &Options {
            messages: 40,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let home = TempDir::new().expect("home");
    install_preferences(home.path(), &fixture.preferences);
    write_config(home.path(), &fixture.chat_storage);
    let preferences = preferences_dest(home.path());
    let outside = vec![
        fixture.root.display().to_string(),
        fixture.chat_storage.display().to_string(),
        fixture.contacts.display().to_string(),
        fixture.preferences.display().to_string(),
        preferences.display().to_string(),
    ];
    Prepared {
        _source: source,
        home,
        outside,
    }
}

fn write_profile(home: &Path) -> PathBuf {
    let path = home.join("no-network.sb");
    fs::write(&path, PROFILE).expect("sandbox profile");
    path
}

fn write_config(home: &Path, database: &Path) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    let text =
        format!("[source]\npath = {path}\n\n[audit]\nenabled = true\nhash_queries = false\n");
    let config = dir.join("config.toml");
    fs::write(&config, text).expect("config");
    let mut permissions = fs::metadata(&config)
        .expect("config metadata")
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&config, permissions).expect("config mode");
}

fn install_preferences(home: &Path, plist: &Path) {
    let dest = preferences_dest(home);
    fs::create_dir_all(dest.parent().expect("preferences parent")).expect("preferences dir");
    fs::copy(plist, &dest).expect("copy plist");
}

fn preferences_dest(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("Library")
        .join("Preferences")
        .join("group.net.whatsapp.WhatsApp.shared.plist")
}

fn loosen_dir(path: &Path) {
    let mut permissions = fs::metadata(path).expect("app dir metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("loosen app dir");
}

fn run_sync(home: &Path, profile: &Path) -> Ran {
    let output = sandboxed(home, profile)
        .arg("sync")
        .output()
        .expect("spawn sandboxed sync");
    Ran {
        code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8(output.stdout).expect("sync stdout"),
        stderr: String::from_utf8(output.stderr).expect("sync stderr"),
    }
}

fn sandboxed(home: &Path, profile: &Path) -> Command {
    let mut cmd = Command::new("sandbox-exec");
    cmd.arg("-f")
        .arg(profile)
        .arg(cargo_bin("wa-mcp"))
        .env("HOME", home)
        .current_dir(home);
    cmd
}

fn summary_value(stdout: &str, label: &str) -> u64 {
    let line = stdout
        .lines()
        .find(|line| line.starts_with(label))
        .unwrap_or_else(|| panic!("sync summary missing {label}:\n{stdout}"));
    let value = line[label.len()..].trim();
    value.parse().unwrap_or_else(|err| {
        panic!("sync summary {label} is not a count ({value:?}): {err}\n{stdout}")
    })
}

fn exercise_serve(home: &Path, profile: &Path) -> ServeRun {
    let mut session = Session::spawn(home, profile);
    let mut frames = Vec::new();
    let mut next_id = 1_i64;
    let mut found = Found {
        chat_id: None,
        message_id: None,
        sensitive: BTreeSet::new(),
    };
    let mut calls = Vec::new();
    let mut sent_args = String::new();

    let id = next_id;
    next_id += 1;
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "privacy", "version": "0"}
        }
    }));
    let initialized = session.recv_id(&mut frames, id);
    assert_eq!(initialized["id"], id, "{initialized}");
    assert!(initialized.get("error").is_none(), "{initialized}");
    assert_eq!(
        initialized["result"]["serverInfo"]["name"], "wa-mcp",
        "{initialized}"
    );

    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    let tools = list_tools(&mut session, &mut frames, &mut next_id);
    let (early, late): (Vec<Tool>, Vec<Tool>) = tools
        .iter()
        .cloned()
        .partition(|tool| !needs_discovered(tool));
    for tool in early.iter().chain(late.iter()) {
        let args = arguments_for(tool, &found);
        sent_args.push_str(&args.to_string());
        let id = next_id;
        next_id += 1;
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": tool.name, "arguments": args}
        }));
        let frame = session.recv_id(&mut frames, id);
        let body = match tool_outcome(&frame) {
            Ok(body) => body,
            Err(message) => {
                panic!(
                    "{} failed: {message}\nstderr:\n{}",
                    tool.name,
                    session.stderr()
                )
            }
        };
        absorb(&body, &mut found);
        if tool.name == "list_chats" {
            assert!(
                found.chat_id.is_some(),
                "list_chats returned no chat id: {body}"
            );
        }
        if tool.name == "search_messages" {
            assert!(
                found.message_id.is_some(),
                "search_messages returned no message id: {body}"
            );
        }
        calls.push(tool.name.clone());
    }

    let (probe_name, probe_args) = probe_call(&tools);
    sent_args.push_str(&probe_args.to_string());
    let id = next_id;
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": probe_name, "arguments": probe_args}
    }));
    let probe = session.recv_id(&mut frames, id);
    let probe_error = match tool_outcome(&probe) {
        Err(message) => message,
        Ok(body) => panic!("privacy probe succeeded: {body}"),
    };
    calls.push(probe_name);

    let finished = session.finish();
    frames.extend(finished.extra_stdout);
    ServeRun {
        code: finished.code,
        frames,
        stderr: finished.stderr,
        calls,
        sensitive: found.sensitive,
        sent_args,
        probe_error,
    }
}

fn list_tools(session: &mut Session, frames: &mut Vec<String>, next_id: &mut i64) -> Vec<Tool> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen = BTreeSet::new();
    loop {
        let params = match &cursor {
            Some(cursor) => json!({"cursor": cursor}),
            None => json!({}),
        };
        let id = *next_id;
        *next_id += 1;
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/list",
            "params": params
        }));
        let listed = session.recv_id(frames, id);
        assert!(listed.get("error").is_none(), "{listed}");
        let result = listed
            .get("result")
            .unwrap_or_else(|| panic!("tools/list has no result: {listed}"));
        let page = result
            .get("tools")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("tools/list has no tools: {listed}"));
        for tool in page {
            let name = tool["name"].as_str().expect("tool name").to_string();
            let schema = tool.get("inputSchema").cloned().unwrap_or(Value::Null);
            tools.push(Tool { name, schema });
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_string);
        let Some(cursor) = cursor.clone() else {
            break;
        };
        assert!(
            seen.insert(cursor),
            "tools/list repeated a cursor: {listed}"
        );
    }
    assert!(!tools.is_empty(), "tools/list returned no tools");
    tools.sort_by(|left, right| left.name.as_bytes().cmp(right.name.as_bytes()));
    tools
}

fn needs_discovered(tool: &Tool) -> bool {
    matches!(
        tool.name.as_str(),
        "get_chat_messages" | "get_message_context"
    ) || required_names(&tool.schema)
        .iter()
        .any(|name| matches!(name.as_str(), "chat" | "message_id"))
}

fn required_names(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn arguments_for(tool: &Tool, found: &Found) -> Value {
    match tool.name.as_str() {
        "search_messages" => json!({"query": QUERY}),
        "get_chat_messages" => json!({"chat": require_chat(found)}),
        "get_message_context" => json!({
            "message_id": require_message(found),
            "before": 0,
            "after": 0
        }),
        "list_chats" | "list_contacts" | "get_stats" | "get_sync_status" => json!({}),
        _ => generic_arguments(&tool.schema, found),
    }
}

fn require_chat(found: &Found) -> i64 {
    found
        .chat_id
        .unwrap_or_else(|| panic!("no chat id from an earlier tool"))
}

fn require_message(found: &Found) -> i64 {
    found
        .message_id
        .unwrap_or_else(|| panic!("no message id from an earlier tool"))
}

fn generic_arguments(schema: &Value, found: &Found) -> Value {
    let properties = schema.get("properties").and_then(Value::as_object);
    let mut args = serde_json::Map::new();
    for name in required_names(schema) {
        let property = properties.and_then(|map| map.get(&name));
        args.insert(name.clone(), filler(&name, property, found));
    }
    Value::Object(args)
}

fn filler(name: &str, property: Option<&Value>, found: &Found) -> Value {
    match name {
        "query" => json!(QUERY),
        "chat" => json!(found.chat_id.unwrap_or(1)),
        "message_id" => json!(found.message_id.unwrap_or(1)),
        _ => match property
            .and_then(|value| value.get("type"))
            .and_then(Value::as_str)
        {
            Some("string") => json!(QUERY),
            Some("integer" | "number") => json!(1),
            Some("boolean") => json!(false),
            Some("array") => json!([]),
            Some("object") => json!({}),
            _ => Value::Null,
        },
    }
}

fn probe_call(tools: &[Tool]) -> (String, Value) {
    if tools.iter().any(|tool| tool.name == "get_chat_messages") {
        return (
            "get_chat_messages".to_string(),
            json!({"chat": "no-such-chat-privacy-probe"}),
        );
    }
    if tools.iter().any(|tool| tool.name == "search_messages") {
        return (
            "search_messages".to_string(),
            json!({"query": QUERY, "cursor": "not-a-cursor"}),
        );
    }
    (tools[0].name.clone(), json!({"cursor": "not-a-cursor"}))
}

fn tool_outcome(frame: &Value) -> Result<Value, String> {
    assert!(frame.get("error").is_none(), "protocol error: {frame}");
    let result = frame
        .get("result")
        .unwrap_or_else(|| panic!("missing result: {frame}"));
    let blocks = result
        .get("content")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("content: {result}"));
    assert_eq!(blocks.len(), 1, "{result}");
    assert_eq!(
        blocks[0].get("type").and_then(Value::as_str),
        Some("text"),
        "{result}"
    );
    let text = blocks[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("text: {result}"))
        .to_string();
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(text);
    }
    serde_json::from_str(&text).map_err(|err| format!("tool text is not JSON: {text}: {err}"))
}

fn absorb(value: &Value, found: &mut Found) {
    match value {
        Value::Object(map) => {
            for key in ["text", "snippet", "name"] {
                if let Some(text) = map.get(key).and_then(Value::as_str)
                    && text.chars().count() >= 4
                {
                    found.sensitive.insert(text.to_string());
                }
            }
            if map.contains_key("message_count")
                && let Some(id) = map.get("id").and_then(Value::as_i64)
                && found.chat_id.is_none()
            {
                found.chat_id = Some(id);
            }
            if map.contains_key("chat_id") {
                if found.message_id.is_none() {
                    found.message_id = map.get("id").and_then(Value::as_i64);
                }
                if found.chat_id.is_none() {
                    found.chat_id = map.get("chat_id").and_then(Value::as_i64);
                }
            }
            for child in map.values() {
                absorb(child, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                absorb(item, found);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn assert_audit(app: &Path, serve: &ServeRun) {
    let path = app.join("audit.jsonl");
    let text = fs::read_to_string(&path).expect("read audit");
    assert!(
        text.ends_with('\n'),
        "audit is not newline-terminated: {text:?}"
    );
    let records: Vec<Value> = text
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|err| panic!("audit line {line}: {err}"))
        })
        .collect();
    let logged: Vec<&str> = records
        .iter()
        .map(|record| {
            assert!(
                record
                    .get("ts")
                    .and_then(Value::as_str)
                    .is_some_and(|ts| ts.contains('T')),
                "audit timestamp: {record}"
            );
            assert!(record.get("args").is_some(), "audit args: {record}");
            assert!(
                record.get("count").and_then(Value::as_u64).is_some(),
                "audit count: {record}"
            );
            record["tool"]
                .as_str()
                .unwrap_or_else(|| panic!("audit tool: {record}"))
        })
        .collect();
    assert_eq!(logged, serve.calls, "audit:\n{text}");
    for text_value in &serve.sensitive {
        if serve.sent_args.contains(text_value) {
            continue;
        }
        assert!(
            !text.contains(text_value),
            "audit contains result text {text_value:?}:\n{text}"
        );
    }
}

fn assert_no_outside_path(label: &str, text: &str, outside: &[String], app: &Path) {
    for path in outside {
        assert!(!text.contains(path), "{label} reveals {path}:\n{text}");
    }
    let canonical = app.canonicalize().ok();
    for token in absolute_paths(text) {
        let path = Path::new(&token);
        let inside = path.starts_with(app)
            || canonical
                .as_ref()
                .is_some_and(|canonical| path.starts_with(canonical));
        assert!(
            inside,
            "{label} path {token} is outside {}:\n{text}",
            app.display()
        );
    }
}

fn absolute_paths(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'/' {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && !is_path_end(bytes[index]) {
            index += 1;
        }
        let token = text[start..index].trim_end_matches(['.', ':', ']', '}', '>']);
        if token.len() > 1 {
            found.push(token.to_string());
        }
    }
    found
}

fn is_path_end(byte: u8) -> bool {
    matches!(
        byte,
        b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'\'' | b',' | b')' | b'(' | b';'
    )
}

fn assert_no_denial(label: &str, text: &str) {
    for marker in DENIAL_MARKERS {
        assert!(
            !text.contains(marker),
            "{label} contains a sandbox denial {marker:?}:\n{text}"
        );
    }
}

fn assert_app_modes(app: &Path) {
    assert_eq!(mode(app), 0o700, "app dir {}", app.display());
    let mut paths = Vec::new();
    walk(app, &mut paths);
    paths.sort_by(|left, right| {
        left.as_os_str()
            .as_encoded_bytes()
            .cmp(right.as_os_str().as_encoded_bytes())
    });
    assert!(
        paths
            .iter()
            .any(|path| path.file_name().and_then(|name| name.to_str()) == Some("index.db")),
        "app dir has no index.db: {paths:?}"
    );
    for path in paths {
        let meta = fs::symlink_metadata(&path)
            .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()));
        assert!(!meta.file_type().is_symlink(), "symlink {}", path.display());
        let bits = meta.permissions().mode() & 0o777;
        if meta.is_dir() {
            assert_eq!(bits, 0o700, "directory {}", path.display());
        } else {
            assert!(meta.is_file(), "not a file {}", path.display());
            assert_eq!(bits, 0o600, "file {}", path.display());
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut children = Vec::new();
    for entry in fs::read_dir(dir).unwrap_or_else(|err| panic!("read {}: {err}", dir.display())) {
        let entry = entry.unwrap_or_else(|err| panic!("dir entry: {err}"));
        children.push(entry.path());
    }
    children.sort_by(|left, right| {
        left.as_os_str()
            .as_encoded_bytes()
            .cmp(right.as_os_str().as_encoded_bytes())
    });
    for path in children {
        let meta = fs::symlink_metadata(&path)
            .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()));
        out.push(path.clone());
        if meta.file_type().is_dir() {
            walk(&path, out);
        }
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path)
        .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

fn snapshot_index(app: &Path) -> IndexSnapshot {
    let db_path = app.join("index.db");
    let db = fs::read(&db_path).unwrap_or_else(|err| panic!("read index: {err}"));
    assert!(db.len() > 100, "index.db is {} bytes", db.len());
    assert!(
        !app.join("index.db-journal").exists(),
        "sync left a rollback journal"
    );
    assert!(
        !app.join("index.db.new").exists(),
        "sync left a staged index"
    );
    IndexSnapshot {
        db,
        lock: read_optional(&app.join("index.lock")),
        wal: read_optional(&app.join("index.db-wal")),
    }
}

fn assert_serve_created_no_writer(app: &Path, before: &IndexSnapshot) {
    let after = fs::read(app.join("index.db")).expect("read index after serve");
    assert_same_bytes("index.db", &before.db, &after);
    assert!(
        !app.join("index.db-journal").exists(),
        "serve created a rollback journal"
    );
    assert!(
        !app.join("index.db.new").exists(),
        "serve created a staged index"
    );
    match (&before.lock, read_optional(&app.join("index.lock"))) {
        (None, None) => {}
        (Some(before_lock), Some(after_lock)) => {
            assert_same_bytes("index.lock", before_lock, &after_lock);
        }
        (None, Some(_)) => panic!("serve created index.lock"),
        (Some(_), None) => panic!("serve removed index.lock"),
    }
    match (&before.wal, read_optional(&app.join("index.db-wal"))) {
        (None, None) => {}
        (Some(before_wal), Some(after_wal)) => {
            assert_same_bytes("index.db-wal", before_wal, &after_wal);
        }
        (None, Some(after_wal)) => assert!(
            after_wal.len() <= WAL_HEADER_LEN,
            "serve created a write-ahead log of {} bytes",
            after_wal.len()
        ),
        (Some(_), None) => panic!("serve removed index.db-wal"),
    }
}

fn assert_same_bytes(label: &str, before: &[u8], after: &[u8]) {
    if before == after {
        return;
    }
    let offset = before
        .iter()
        .zip(after.iter())
        .position(|(left, right)| left != right)
        .unwrap_or(before.len().min(after.len()));
    panic!(
        "{label} changed at byte {offset} (before {} bytes, after {} bytes)",
        before.len(),
        after.len()
    );
}

fn read_optional(path: &Path) -> Option<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => panic!("read {}: {err}", path.display()),
    }
}

fn assert_only_frames(frames: &[String]) {
    assert!(!frames.is_empty(), "stdout was empty");
    for line in frames {
        assert!(
            line.ends_with('\n'),
            "frame is missing its newline: {line:?}"
        );
        let body = line.trim_end_matches(['\r', '\n']);
        assert!(!body.is_empty(), "blank stdout line");
        let value: Value = serde_json::from_str(body)
            .unwrap_or_else(|err| panic!("stdout is not JSON: {line:?}: {err}"));
        assert_eq!(
            value.get("jsonrpc").and_then(Value::as_str),
            Some("2.0"),
            "{value}"
        );
        let framed = value.get("id").is_some() || value.get("method").is_some();
        assert!(framed, "stdout line is not a JSON-RPC frame: {value}");
        assert!(value.get("error").is_none(), "error frame: {value}");
    }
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

impl Session {
    fn spawn(home: &Path, profile: &Path) -> Self {
        let mut child = sandboxed(home, profile)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sandboxed wa-mcp serve");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = std::sync::mpsc::channel();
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
        Self {
            child: Some(child),
            stdin: Some(stdin),
            lines: Some(rx),
            stdout_thread: Some(stdout_thread),
            stderr_thread: Some(stderr_thread),
            stderr_buf,
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").expect("write frame");
        stdin.flush().expect("flush frame");
    }

    fn recv_id(&mut self, frames: &mut Vec<String>, id: i64) -> Value {
        let started = Instant::now();
        loop {
            let line = self.read_line();
            let value: Value = serde_json::from_str(line.trim_end_matches(['\r', '\n']))
                .unwrap_or_else(|err| panic!("stdout is not JSON: {line:?}: {err}"));
            frames.push(line);
            if value.get("id").and_then(Value::as_i64) == Some(id) {
                return value;
            }
            if started.elapsed() > FRAME_WAIT {
                panic!("no frame with id {id}\nstderr:\n{}", self.stderr());
            }
        }
    }

    fn read_line(&mut self) -> String {
        let lines = self.lines.as_ref().expect("stdout open");
        match lines.recv_timeout(FRAME_WAIT) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => panic!("stdout read failed: {err}\nstderr:\n{}", self.stderr()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for a frame\nstderr:\n{}", self.stderr())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("stdout closed before a frame\nstderr:\n{}", self.stderr())
            }
        }
    }

    fn stderr(&self) -> String {
        self.stderr_buf
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn finish(mut self) -> Finished {
        drop(self.stdin.take());
        let mut child = self.child.take().expect("child");
        let status = wait_for_exit(&mut child, EXIT_WAIT);
        let code = status.code();
        if let Some(handle) = self.stdout_thread.take() {
            handle.join().expect("stdout thread");
        }
        let mut extra_stdout = Vec::new();
        if let Some(lines) = self.lines.take() {
            while let Ok(line) = lines.try_recv() {
                extra_stdout.push(line.expect("stdout read"));
            }
        }
        if let Some(handle) = self.stderr_thread.take() {
            handle.join().expect("stderr thread");
        }
        Finished {
            code,
            extra_stdout,
            stderr: self.stderr(),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

fn wait_for_exit(child: &mut Child, limit: Duration) -> ExitStatus {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) if started.elapsed() < limit => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let status = child.wait().expect("wait after kill");
                panic!("serve still running after {limit:?}; killed ({status})");
            }
            Err(err) => panic!("wait for serve: {err}"),
        }
    }
}
