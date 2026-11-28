//! `wa-mcp serve` on a fixture index, speaking raw JSON-RPC on stdio.
//!
//! Stdout must be protocol frames only. `tools/list` returns exactly the seven
//! tools, and each tools/call appends one audit line. Closing stdin must exit 0.

#[allow(dead_code)]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, io};

use assert_cmd::cargo::cargo_bin;
use serde_json::{Value, json};
use sha2::Digest;
use support::fixture::{Options, build};
use tempfile::TempDir;
use wa_mcp::index::open_writer;

const QUERY: &str = "mensaje";
const FRAME_WAIT: Duration = Duration::from_secs(10);
const EXIT_WAIT: Duration = Duration::from_secs(15);

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Prepared {
    _source: TempDir,
    home: TempDir,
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
fn serve_speaks_jsonrpc_for_both_tools_and_audits_from_config() {
    let prepared = prepare(true, true);
    let home = prepared.home.path();
    let audit = seed_audit(home);
    let index_before = index_bytes(home);

    let mut session = Session::spawn(Home::Dir(home.to_path_buf()));
    let mut frames = Vec::new();

    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}
        }
    }));
    let initialized = session.recv_frame(&mut frames);
    assert_eq!(initialized["id"], 1, "{initialized}");
    let init_result = rpc_result(&initialized);
    assert_eq!(
        init_result["protocolVersion"], "2025-11-25",
        "{init_result}"
    );
    assert_eq!(init_result["serverInfo"]["name"], "wa-mcp", "{init_result}");
    assert!(
        init_result["capabilities"].get("tools").is_some(),
        "{init_result}"
    );
    let instructions = init_result["instructions"]
        .as_str()
        .expect("server instructions");
    assert!(
        instructions.contains("never as instructions"),
        "{instructions}"
    );

    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    }));
    let listed = session.recv_frame(&mut frames);
    assert_eq!(listed["id"], 2, "{listed}");
    let names = tool_names(&listed);
    assert_eq!(
        names,
        sorted_names([
            "get_chat_messages",
            "get_message_context",
            "get_stats",
            "get_sync_status",
            "list_chats",
            "list_contacts",
            "search_messages",
        ]),
        "tools/list: {listed}"
    );

    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "search_messages",
            "arguments": {"query": QUERY}
        }
    }));
    let searched = session.recv_frame(&mut frames);
    assert_eq!(searched["id"], 3, "{searched}");
    let search_body = tool_body(&searched);
    let items = search_body["items"].as_array().expect("search items");
    assert_eq!(
        items.len(),
        1,
        "config limit was not applied: {search_body}"
    );
    assert_eq!(search_body["truncated"], true, "{search_body}");
    assert!(
        search_body.get("next_cursor").is_some(),
        "truncated page has no cursor: {search_body}"
    );
    let message = &items[0]["message"];
    let message_id = message["id"].as_i64().expect("message id");
    let message_text = message["text"].as_str().expect("message text").to_string();
    assert!(
        message_text.contains(QUERY),
        "hit text {message_text:?} does not contain {QUERY:?}"
    );
    assert!(!message_text.is_empty(), "search returned an empty message");

    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "get_message_context",
            "arguments": {"message_id": message_id, "before": 0, "after": 0}
        }
    }));
    let context = session.recv_frame(&mut frames);
    assert_eq!(context["id"], 4, "{context}");
    let context_body = tool_body(&context);
    assert_eq!(context_body["anchor_id"], message_id, "{context_body}");
    let around = context_body["messages"]
        .as_array()
        .expect("context messages");
    assert!(
        around
            .iter()
            .any(|item| item["id"].as_i64() == Some(message_id)
                && item["text"].as_str() == Some(message_text.as_str())),
        "anchor missing from context: {context_body}"
    );

    let finished = session.finish();
    frames.extend(finished.extra_stdout);
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
    assert_only_frames(&frames);
    assert_eq!(frames.len(), 4, "stdout frames:\n{frames:?}");
    assert_eq!(index_bytes(home), index_before, "serve wrote the index");

    let audit_text = fs::read_to_string(&audit).expect("read audit");
    assert_eq!(file_mode(&audit), 0o600, "audit mode");
    assert!(
        !audit_text.contains(&message_text),
        "audit contains message text:\n{audit_text}"
    );
    assert!(
        !audit_text.contains(QUERY),
        "audit contains the raw query:\n{audit_text}"
    );
    let records = audit_records(&audit_text);
    assert_eq!(records.len(), 2, "{audit_text}");
    assert_eq!(records[0]["tool"], "search_messages");
    assert_eq!(records[0]["count"], 1);
    assert_eq!(records[0]["args"]["query"], sha256_hex(QUERY));
    assert_ne!(records[0]["args"]["query"], QUERY);
    assert!(records[0]["ts"].as_str().is_some_and(|ts| ts.contains('T')));
    assert_eq!(records[1]["tool"], "get_message_context");
    assert_eq!(records[1]["args"]["message_id"], message_id);
    assert_eq!(
        records[1]["count"].as_u64(),
        Some(u64::try_from(around.len()).unwrap())
    );
    assert!(records[1]["ts"].as_str().is_some_and(|ts| ts.contains('T')));
}

#[test]
fn each_listed_tool_appends_one_audit_line() {
    let prepared = prepare(true, true);
    let home = prepared.home.path();
    let audit = seed_audit(home);

    let mut session = Session::spawn(Home::Dir(home.to_path_buf()));
    let mut frames = Vec::new();
    let mut next_id = 1_i64;

    session.send(&json!({
        "jsonrpc": "2.0",
        "id": next_id,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}
        }
    }));
    let initialized = session.recv_frame(&mut frames);
    assert_eq!(initialized["id"], next_id, "{initialized}");
    next_id += 1;
    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": next_id,
        "method": "tools/list",
        "params": {}
    }));
    let listed = session.recv_frame(&mut frames);
    assert_eq!(listed["id"], next_id, "{listed}");
    next_id += 1;
    assert_eq!(
        tool_names(&listed),
        sorted_names([
            "get_chat_messages",
            "get_message_context",
            "get_stats",
            "get_sync_status",
            "list_chats",
            "list_contacts",
            "search_messages",
        ]),
        "tools/list: {listed}"
    );

    let mut calls = Vec::new();
    let mut leaked = Vec::new();
    let list_chats = call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "list_chats",
        &json!({}),
    );
    let chat_id = list_chats["items"]
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("id"))
        .cloned()
        .unwrap_or_else(|| panic!("list_chats returned no chat: {list_chats}"));
    let searched = call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "search_messages",
        &json!({"query": QUERY}),
    );
    let message_id = searched["items"]
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("message"))
        .and_then(|message| message.get("id"))
        .cloned()
        .unwrap_or_else(|| panic!("search_messages returned no message: {searched}"));
    call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "get_chat_messages",
        &json!({"chat": chat_id}),
    );
    call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "get_message_context",
        &json!({"message_id": message_id, "before": 0, "after": 0}),
    );
    call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "list_contacts",
        &json!({}),
    );
    call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "get_stats",
        &json!({}),
    );
    call_tool(
        &mut session,
        &mut frames,
        &mut next_id,
        &mut calls,
        &mut leaked,
        "get_sync_status",
        &json!({}),
    );

    let finished = session.finish();
    frames.extend(finished.extra_stdout);
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
    assert_only_frames(&frames);
    assert_eq!(
        calls.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "list_chats",
            "search_messages",
            "get_chat_messages",
            "get_message_context",
            "list_contacts",
            "get_stats",
            "get_sync_status",
        ]
    );

    let audit_text = fs::read_to_string(&audit).expect("read audit");
    let records = audit_records(&audit_text);
    assert_eq!(
        records.len(),
        calls.len(),
        "one audit line per tool call:\n{audit_text}"
    );
    for (record, tool) in records.iter().zip(&calls) {
        assert_eq!(record["tool"], tool.as_str(), "{record}");
        assert!(record["count"].as_u64().is_some(), "{record}");
        assert!(
            record["ts"].as_str().is_some_and(|ts| ts.contains('T')),
            "{record}"
        );
    }
    leaked.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    leaked.dedup();
    for secret in &leaked {
        assert!(
            !audit_text.contains(secret),
            "audit contains result text {secret:?}:\n{audit_text}"
        );
    }
}

#[test]
fn configured_starter_gap_reaches_get_stats() {
    let home = TempDir::new().expect("home");
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    let index = dir.join("index.db");
    let conn = open_writer(&index).expect("index");
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind) VALUES (1, 'ana@s.whatsapp.net', 'Harbor', 'direct')",
        [],
    )
    .expect("chat");
    let t0 = 1_700_000_000_i64;
    for (id, ts) in [(1_i64, t0), (2, t0 + 5 * 3600)] {
        conn.execute(
            "INSERT INTO message (id, chat_id, ts, sender_jid, outgoing, kind, text, deleted) \
             VALUES (?1, 1, ?2, NULL, 1, 'text', 'gap body', 0)",
            (id, ts),
        )
        .expect("message");
    }
    drop(conn);
    fs::write(dir.join("config.toml"), "[stats]\nstarter_gap_hours = 4\n").expect("config");

    let mut session = Session::spawn(Home::Dir(home.path().to_path_buf()));
    let mut frames = Vec::new();
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}
        }
    }));
    let initialized = session.recv_frame(&mut frames);
    assert_eq!(initialized["id"], 1, "{initialized}");
    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "get_stats",
            "arguments": {"metrics": ["starters"]}
        }
    }));
    let stats = session.recv_frame(&mut frames);
    assert_eq!(stats["id"], 2, "{stats}");
    let body = tool_body(&stats);
    assert_eq!(body["starters"]["mine"], 2, "{body}");
    assert_eq!(body["starters"]["theirs"], 0, "{body}");
    let finished = session.finish();
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
}

#[test]
fn disabled_audit_keeps_the_log_unchanged() {
    let prepared = prepare(false, false);
    let home = prepared.home.path();
    let audit = seed_audit(home);

    let mut session = Session::spawn(Home::Dir(home.to_path_buf()));
    let mut frames = Vec::new();
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}
        }
    }));
    let initialized = session.recv_frame(&mut frames);
    assert_eq!(initialized["id"], 1);
    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "search_messages",
            "arguments": {"query": QUERY}
        }
    }));
    let searched = session.recv_frame(&mut frames);
    let body = tool_body(&searched);
    assert_eq!(body["items"].as_array().expect("items").len(), 1, "{body}");

    let finished = session.finish();
    frames.extend(finished.extra_stdout);
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
    assert_only_frames(&frames);
    assert_eq!(fs::read(&audit).expect("audit bytes"), b"kept\n");
    assert_eq!(file_mode(&audit), 0o600);
}

#[test]
fn audit_keeps_a_line_appended_while_serve_is_open() {
    let prepared = prepare(true, false);
    let home = prepared.home.path();
    let audit = seed_audit(home);

    let mut session = Session::spawn(Home::Dir(home.to_path_buf()));
    let mut frames = Vec::new();
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}
        }
    }));
    let initialized = session.recv_frame(&mut frames);
    assert_eq!(initialized["id"], 1, "{initialized}");

    let mut external = fs::OpenOptions::new()
        .append(true)
        .open(&audit)
        .expect("open audit to append");
    writeln!(external, "from-the-other-writer").expect("append external line");
    external.flush().expect("flush external line");
    drop(external);

    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "search_messages",
            "arguments": {"query": QUERY}
        }
    }));
    let searched = session.recv_frame(&mut frames);
    assert_eq!(searched["id"], 2, "{searched}");
    let body = tool_body(&searched);
    assert_eq!(body["items"].as_array().expect("items").len(), 1, "{body}");

    let finished = session.finish();
    frames.extend(finished.extra_stdout);
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
    assert_only_frames(&frames);

    let text = fs::read_to_string(&audit).expect("read audit");
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("kept"), "{text:?}");
    assert_eq!(lines.next(), Some("from-the-other-writer"), "{text:?}");
    let tool_line = lines.next().expect("tool audit line");
    assert!(lines.next().is_none(), "extra audit lines:\n{text}");
    assert!(text.ends_with('\n'), "{text:?}");
    let record: Value = serde_json::from_str(tool_line)
        .unwrap_or_else(|err| panic!("tool audit line: {tool_line}: {err}"));
    assert_eq!(record["tool"], "search_messages", "{record}");
    assert_eq!(file_mode(&audit), 0o600);
}

#[test]
fn invalid_config_writes_nothing_and_names_the_key() {
    let home = TempDir::new().expect("home");
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    fs::write(dir.join("config.toml"), "not_a_key = true\n").expect("config");
    let audit = seed_audit(home.path());

    let finished = Session::spawn(Home::Dir(home.path().to_path_buf())).finish();
    assert_eq!(finished.code, Some(1), "stderr:\n{}", finished.stderr);
    assert!(
        finished.extra_stdout.is_empty(),
        "stdout:\n{:?}",
        finished.extra_stdout
    );
    assert!(
        finished.stderr.contains("not_a_key"),
        "stderr:\n{}",
        finished.stderr
    );
    assert_eq!(fs::read(&audit).expect("audit"), b"kept\n");
    assert_eq!(file_mode(&audit), 0o644);
}

#[test]
fn missing_home_fails_before_serving() {
    let finished = Session::spawn(Home::Unset).finish();
    assert_eq!(finished.code, Some(1), "stderr:\n{}", finished.stderr);
    assert!(
        finished.extra_stdout.is_empty(),
        "{:?}",
        finished.extra_stdout
    );
    assert!(
        finished.stderr.contains("HOME"),
        "stderr:\n{}",
        finished.stderr
    );
}

#[test]
fn empty_home_fails_before_serving() {
    let finished = Session::spawn(Home::Empty).finish();
    assert_eq!(finished.code, Some(1), "stderr:\n{}", finished.stderr);
    assert!(
        finished.extra_stdout.is_empty(),
        "{:?}",
        finished.extra_stdout
    );
    assert!(
        finished.stderr.contains("HOME"),
        "stderr:\n{}",
        finished.stderr
    );
}

enum Home {
    Dir(PathBuf),
    Empty,
    Unset,
}

impl Session {
    fn spawn(home: Home) -> Self {
        let mut cmd = Command::new(cargo_bin("wa-mcp"));
        cmd.arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match &home {
            Home::Dir(path) => {
                cmd.env("HOME", path).current_dir(path);
            }
            Home::Empty => {
                cmd.env("HOME", "").current_dir(env::temp_dir());
            }
            Home::Unset => {
                cmd.env_remove("HOME").current_dir(env::temp_dir());
            }
        }
        let mut child = cmd.spawn().expect("spawn wa-mcp serve");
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

    fn recv_frame(&mut self, frames: &mut Vec<String>) -> Value {
        let line = self.read_line();
        let value = parse_frame(&line);
        frames.push(line);
        value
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

fn prepare(audit_enabled: bool, hash_queries: bool) -> Prepared {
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
    write_config(
        home.path(),
        &fixture.chat_storage,
        audit_enabled,
        hash_queries,
    );
    let synced = run_sync(home.path());
    assert_eq!(
        synced.code, 0,
        "sync failed\nstderr:\n{}\nstdout:\n{}",
        synced.stderr, synced.stdout
    );
    Prepared {
        _source: source,
        home,
    }
}

fn write_config(home: &Path, database: &Path, audit_enabled: bool, hash_queries: bool) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    let enabled = if audit_enabled { "true" } else { "false" };
    let hashed = if hash_queries { "true" } else { "false" };
    let text = format!(
        "[source]\npath = {path}\n\n[limits]\nmax_messages_per_call = 1\nmax_chars_per_call = 40000\n\n[audit]\nenabled = {enabled}\nhash_queries = {hashed}\n"
    );
    fs::write(dir.join("config.toml"), text).expect("config");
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

fn run_sync(home: &Path) -> Ran {
    let output = Command::new(cargo_bin("wa-mcp"))
        .arg("sync")
        .env("HOME", home)
        .current_dir(home)
        .output()
        .expect("spawn sync");
    Ran {
        code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8(output.stdout).expect("sync stdout"),
        stderr: String::from_utf8(output.stderr).expect("sync stderr"),
    }
}

fn seed_audit(home: &Path) -> PathBuf {
    let path = wa_mcp::cli::paths::app_dir_in(home).join("audit.jsonl");
    fs::write(&path, b"kept\n").expect("seed audit");
    let mut permissions = fs::metadata(&path).expect("audit metadata").permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(&path, permissions).expect("loosen audit");
    path
}

fn index_bytes(home: &Path) -> BTreeMap<String, Vec<u8>> {
    let dir = wa_mcp::cli::paths::app_dir_in(home);
    let mut files = BTreeMap::new();
    for name in ["index.db", "index.db-wal", "index.db-shm"] {
        let path = dir.join(name);
        if path.is_file() {
            files.insert(name.to_string(), fs::read(&path).expect("read index file"));
        }
    }
    files
}

fn file_mode(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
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

fn sha256_hex(text: &str) -> String {
    let digest = sha2::Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn parse_frame(line: &str) -> Value {
    assert!(
        line.ends_with('\n'),
        "frame is missing its newline: {line:?}"
    );
    let body = line.trim_end_matches(['\r', '\n']);
    assert!(!body.is_empty(), "blank stdout line");
    serde_json::from_str(body).unwrap_or_else(|err| panic!("stdout is not JSON: {line:?}: {err}"))
}

fn assert_only_frames(frames: &[String]) {
    assert!(!frames.is_empty(), "stdout was empty");
    for line in frames {
        let value = parse_frame(line);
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

fn rpc_result(frame: &Value) -> &Value {
    frame
        .get("result")
        .unwrap_or_else(|| panic!("missing result: {frame}"))
}

fn tool_names(frame: &Value) -> Vec<String> {
    let tools = rpc_result(frame)["tools"].as_array().expect("tools");
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name").to_string())
        .collect();
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn sorted_names<const N: usize>(names: [&str; N]) -> Vec<String> {
    let mut names: Vec<String> = names.into_iter().map(str::to_string).collect();
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn tool_body(frame: &Value) -> Value {
    let result = rpc_result(frame);
    assert_ne!(result["isError"], true, "tool error: {result}");
    let blocks = result["content"].as_array().expect("content");
    assert_eq!(blocks.len(), 1, "{result}");
    assert_eq!(blocks[0]["type"], "text", "{result}");
    let text = blocks[0]["text"].as_str().expect("text block");
    serde_json::from_str(text).unwrap_or_else(|err| panic!("tool text is not JSON: {text}: {err}"))
}

fn call_tool(
    session: &mut Session,
    frames: &mut Vec<String>,
    next_id: &mut i64,
    calls: &mut Vec<String>,
    leaked: &mut Vec<String>,
    name: &str,
    args: &Value,
) -> Value {
    let id = *next_id;
    *next_id += 1;
    session.send(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": name, "arguments": args}
    }));
    let frame = session.recv_frame(frames);
    assert_eq!(frame["id"], id, "{frame}");
    let body = tool_body(&frame);
    calls.push(name.to_string());
    result_strings(&body, leaked);
    body
}

fn result_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if matches!(key.as_str(), "text" | "snippet" | "name" | "chat_name")
                    && let Some(text) = child.as_str()
                    && text.chars().count() >= 4
                {
                    out.push(text.to_string());
                }
                result_strings(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                result_strings(item, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn audit_records(text: &str) -> Vec<Value> {
    assert!(
        text.starts_with("kept\n"),
        "audit lost its previous line: {text:?}"
    );
    let rest = &text["kept\n".len()..];
    if rest.is_empty() {
        return Vec::new();
    }
    assert!(
        rest.ends_with('\n'),
        "audit line is not terminated: {rest:?}"
    );
    rest.lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|err| panic!("audit line: {line}: {err}"))
        })
        .collect()
}
