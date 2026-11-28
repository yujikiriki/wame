//! One audit line when a tool call's arguments fail to deserialize (FR-039).
//!
//! In-process calls go through the stdio handler over an in-memory pipe.
//! The binary check sets `HOME` on the child to a temp directory.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use rmcp::ServiceExt;
use rmcp::service::RunningService;
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use wa_mcp::mcp::page::Limits;
use wa_mcp::mcp::server::Server;
use wa_mcp::mcp::types::{
    GetChatMessagesParams, GetMessageContextParams, GetStatsParams, GetSyncStatusParams,
    ListChatsParams, ListContactsParams, SearchMessagesParams,
};

const PREFIX: &str = "failed to deserialize parameters";
const PROTOCOL: &str = "2025-11-25";

#[derive(Debug, Deserialize)]
struct Audit {
    ts: String,
    tool: String,
    args: Value,
    count: u64,
}

struct Session {
    writer: tokio::io::DuplexStream,
    reader: tokio::io::BufReader<tokio::io::DuplexStream>,
    running: RunningService<rmcp::RoleServer, Server>,
    next_id: i64,
}

fn limits() -> Limits {
    Limits {
        max_messages_per_call: 200,
        max_chars_per_call: 40_000,
    }
}

fn open_server(dir: &Path, hash_queries: bool) -> (Server, PathBuf) {
    let audit_path = dir.join("audit.jsonl");
    let audit = File::create(&audit_path).expect("audit file");
    let server = Server::new(dir.join("index.db"), limits(), audit, hash_queries);
    (server, audit_path)
}

fn rejects(tool: &str, args: &Value) -> bool {
    match tool {
        "list_chats" => serde_json::from_value::<ListChatsParams>(args.clone()).is_err(),
        "get_chat_messages" => {
            serde_json::from_value::<GetChatMessagesParams>(args.clone()).is_err()
        }
        "search_messages" => serde_json::from_value::<SearchMessagesParams>(args.clone()).is_err(),
        "get_message_context" => {
            serde_json::from_value::<GetMessageContextParams>(args.clone()).is_err()
        }
        "list_contacts" => serde_json::from_value::<ListContactsParams>(args.clone()).is_err(),
        "get_stats" => serde_json::from_value::<GetStatsParams>(args.clone()).is_err(),
        "get_sync_status" => serde_json::from_value::<GetSyncStatusParams>(args.clone()).is_err(),
        other => panic!("unknown tool {other}"),
    }
}

fn audited_args(args: &Value, hash_queries: bool) -> Value {
    let mut logged = args.clone();
    if !hash_queries {
        return logged;
    }
    let Some(query) = logged
        .get("query")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return logged;
    };
    let hashed = sha256_hex(&query);
    logged
        .as_object_mut()
        .expect("arguments object")
        .insert("query".to_string(), Value::String(hashed));
    logged
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn audit_records(path: &Path) -> Vec<(String, Audit)> {
    let text = fs::read_to_string(path).expect("read audit");
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let record = serde_json::from_str(line).unwrap_or_else(|err| {
                panic!("audit line is not the contract object: {line}: {err}")
            });
            (line.to_string(), record)
        })
        .collect()
}

fn denial_cases() -> Vec<(&'static str, Value)> {
    let mut cases = vec![
        ("list_chats", json!({"limit": "ten"})),
        ("list_chats", json!({"kind": "forum"})),
        ("list_chats", json!({"sort": "sideways"})),
        ("get_chat_messages", json!({})),
        ("get_chat_messages", json!({"chat": true})),
        (
            "get_chat_messages",
            json!({"chat": "Ana", "direction": "sideways"}),
        ),
        ("search_messages", json!({})),
        (
            "search_messages",
            json!({"query": "lantern", "limit": "ten"}),
        ),
        (
            "search_messages",
            json!({"query": "lantern", "rank": "magic"}),
        ),
        (
            "search_messages",
            json!({"query": "lantern", "kinds": ["nope"]}),
        ),
        ("get_message_context", json!({})),
        ("get_message_context", json!({"message_id": "nope"})),
        (
            "get_message_context",
            json!({"message_id": 1, "before": "five"}),
        ),
        ("list_contacts", json!({"limit": "ten"})),
        ("list_contacts", json!({"query": 1})),
        ("get_stats", json!({"top": "ten"})),
        ("get_stats", json!({"group_by": "planet"})),
        ("get_stats", json!({"metrics": ["nope"]})),
    ];
    let sync = json!({"limit": "ten"});
    if rejects("get_sync_status", &sync) {
        cases.push(("get_sync_status", sync));
    }
    cases
}

fn accepted_cases() -> Vec<(&'static str, Value)> {
    vec![
        ("list_chats", json!({})),
        ("get_chat_messages", json!({"chat": "Ana"})),
        ("search_messages", json!({"query": "lantern"})),
        ("get_message_context", json!({"message_id": 1})),
        ("list_contacts", json!({})),
        ("get_stats", json!({})),
        ("get_sync_status", json!({})),
    ]
}

impl Session {
    async fn start(server: Server) -> Self {
        let (client_read, server_write) = tokio::io::duplex(1024 * 1024);
        let (server_read, client_write) = tokio::io::duplex(1024 * 1024);
        let started = tokio::spawn(async move { server.serve((server_read, server_write)).await });
        let mut writer = client_write;
        send_json(
            &mut writer,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": PROTOCOL,
                    "capabilities": {},
                    "clientInfo": {"name": "audit", "version": "0"}
                }
            }),
        )
        .await;
        let running = started
            .await
            .expect("serve task")
            .expect("server initialized");
        let mut session = Self {
            writer,
            reader: tokio::io::BufReader::new(client_read),
            running,
            next_id: 2,
        };
        let init = session.next_frame().await;
        assert_eq!(init["id"], 1, "{init}");
        assert!(init.get("error").is_none(), "{init}");
        send_json(
            &mut session.writer,
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
        )
        .await;
        session
    }

    async fn call(&mut self, tool: &str, args: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        send_json(
            &mut self.writer,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": tool, "arguments": args}
            }),
        )
        .await;
        let frame = self.next_frame().await;
        assert_eq!(frame["id"], id, "{frame}");
        frame
    }

    async fn next_frame(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut line = String::new();
            loop {
                line.clear();
                let read = self.reader.read_line(&mut line).await.expect("read frame");
                assert!(read > 0, "server closed the pipe");
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(trimmed)
                    .unwrap_or_else(|err| panic!("stdout is not JSON: {trimmed}: {err}"));
                if value.get("id").is_some() {
                    return value;
                }
            }
        })
        .await
        .expect("timed out waiting for a frame")
    }

    async fn shutdown(self) {
        drop(self.writer);
        let _ = self.running.cancel().await;
    }
}

async fn send_json(writer: &mut tokio::io::DuplexStream, value: &Value) {
    let mut line = serde_json::to_string(value).expect("request json");
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .expect("write request");
    writer.flush().await.expect("flush request");
}

fn tool_error_text(frame: &Value) -> String {
    assert!(
        frame.get("error").is_none(),
        "protocol error instead of a tool result: {frame}"
    );
    let result = frame
        .get("result")
        .unwrap_or_else(|| panic!("missing result: {frame}"));
    assert_eq!(
        result.get("isError").and_then(Value::as_bool),
        Some(true),
        "{result}"
    );
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("error text missing: {result}"))
        .to_string()
}

fn assert_audit_shape(raw: &str, record: &Audit) {
    assert!(!record.ts.is_empty(), "{raw}");
    assert!(record.ts.contains('T'), "{raw}");
    let ts = raw.find("\"ts\"").expect("ts");
    let tool = raw.find("\"tool\"").expect("tool");
    let args = raw.find("\"args\"").expect("args");
    let count = raw.find("\"count\"").expect("count");
    assert!(ts < tool && tool < args && args < count, "{raw}");
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_arguments_append_one_audit_line() {
    let cases = denial_cases();
    for tool in [
        "list_chats",
        "get_chat_messages",
        "search_messages",
        "get_message_context",
        "list_contacts",
        "get_stats",
    ] {
        assert!(
            cases.iter().any(|(name, _)| *name == tool),
            "{tool} has no malformed call"
        );
    }
    for (tool, args) in &cases {
        assert!(rejects(tool, args), "{tool} accepted {args}");
    }

    let dir = TempDir::new().expect("temp");
    let (server, audit_path) = open_server(dir.path(), false);
    let mut session = Session::start(server).await;
    let mut texts = Vec::new();
    for (tool, args) in &cases {
        let frame = session.call(tool, args).await;
        let text = tool_error_text(&frame);
        assert!(
            text.starts_with(PREFIX),
            "{tool} error is not rmcp's parameter text: {text}"
        );
        assert!(!text.contains('/'), "{tool} error contains a path: {text}");
        texts.push(text);
    }
    session.shutdown().await;

    assert!(
        texts.iter().any(|text| text.contains("invalid type")),
        "no wrong-type error: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.contains("missing field")),
        "no missing-field error: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.contains("unknown variant")),
        "no unknown-enum error: {texts:?}"
    );

    let records = audit_records(&audit_path);
    assert_eq!(records.len(), cases.len(), "audit lines: {records:?}");
    for ((raw, record), (tool, args)) in records.iter().zip(&cases) {
        assert_audit_shape(raw, record);
        assert_eq!(record.tool, *tool, "{raw}");
        assert_eq!(record.count, 0, "{raw}");
        assert_eq!(record.args, audited_args(args, false), "{raw}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_query_is_hashed_and_other_args_stay_raw() {
    let cases = [
        (
            "search_messages",
            json!({"query": "lantern", "limit": "ten"}),
        ),
        ("list_chats", json!({"query": "Ana", "kind": "forum"})),
        ("list_contacts", json!({"query": "Ana", "limit": "ten"})),
        ("search_messages", json!({"query": 7})),
    ];
    for (tool, args) in &cases {
        assert!(rejects(tool, args), "{tool} accepted {args}");
    }

    let dir = TempDir::new().expect("temp");
    let (server, audit_path) = open_server(dir.path(), true);
    let mut session = Session::start(server).await;
    for (tool, args) in &cases {
        let frame = session.call(tool, args).await;
        let text = tool_error_text(&frame);
        assert!(text.starts_with(PREFIX), "{text}");
        assert!(!text.contains('/'), "{text}");
    }
    session.shutdown().await;

    let records = audit_records(&audit_path);
    assert_eq!(records.len(), cases.len(), "{records:?}");
    for ((raw, record), (tool, args)) in records.iter().zip(&cases) {
        assert_eq!(record.tool, *tool, "{raw}");
        assert_eq!(record.count, 0, "{raw}");
        assert_eq!(record.args, audited_args(args, true), "{raw}");
    }
    let lantern = &records[0].0;
    assert!(!lantern.contains("lantern"), "{lantern}");
    assert!(lantern.contains(&sha256_hex("lantern")), "{lantern}");
    assert!(records[3].0.contains("\"query\":7"), "{}", records[3].0);
}

#[tokio::test(flavor = "current_thread")]
async fn accepted_calls_append_exactly_one_audit_line() {
    let cases = accepted_cases();
    assert_eq!(cases.len(), 7);
    for (tool, args) in &cases {
        assert!(!rejects(tool, args), "{tool} rejected {args}");
    }

    let dir = TempDir::new().expect("temp");
    let (server, audit_path) = open_server(dir.path(), false);
    let mut session = Session::start(server).await;
    for (tool, args) in &cases {
        let frame = session.call(tool, args).await;
        let text = tool_error_text(&frame);
        assert!(
            !text.starts_with(PREFIX),
            "{tool} treated valid arguments as a deserialize failure: {text}"
        );
        assert!(!text.contains('/'), "{tool} error contains a path: {text}");
    }
    session.shutdown().await;

    let records = audit_records(&audit_path);
    assert_eq!(records.len(), cases.len(), "one line per call: {records:?}");
    for ((raw, record), (tool, _)) in records.iter().zip(&cases) {
        assert_audit_shape(raw, record);
        assert_eq!(record.tool, *tool, "{raw}");
        assert_eq!(record.count, 0, "{raw}");
    }
}

fn json_leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| json!(number)),
        (1u32..40).prop_map(|number| json!(f64::from(number) + 0.5)),
        "[ -~]{0,24}".prop_map(Value::String),
    ]
}

fn object_without(banned: &'static [&'static str]) -> impl Strategy<Value = Value> {
    prop::collection::hash_map(
        "[a-z]{1,8}".prop_filter("reserved field", move |key| !banned.contains(&key.as_str())),
        json_leaf(),
        0..=5,
    )
    .prop_map(|entries| {
        let mut object = serde_json::Map::new();
        for (key, value) in entries {
            object.insert(key, value);
        }
        Value::Object(object)
    })
}

fn unknown_word(valid: &'static [&'static str]) -> impl Strategy<Value = String> {
    "[a-z_]{1,16}".prop_filter("known enum", move |word| !valid.contains(&word.as_str()))
}

fn bad_count() -> impl Strategy<Value = Value> {
    prop_oneof![
        "[a-z]{1,12}".prop_map(Value::String),
        any::<bool>().prop_map(Value::Bool),
        (-10_000i64..=-1).prop_map(|number| json!(number)),
        (1u32..40).prop_map(|number| json!(f64::from(number) + 0.5)),
    ]
}

fn malformed_call() -> impl Strategy<Value = (String, Value)> {
    prop_oneof![
        object_without(&["query"]).prop_map(|args| ("search_messages".to_string(), args)),
        object_without(&["chat"]).prop_map(|args| ("get_chat_messages".to_string(), args)),
        object_without(&["message_id"]).prop_map(|args| ("get_message_context".to_string(), args)),
        (
            "[ -~]{0,24}",
            unknown_word(&["direct", "group", "broadcast"])
        )
            .prop_map(|(query, kind)| (
                "list_chats".to_string(),
                json!({"query": query, "kind": kind})
            )),
        ("[ -~]{1,24}", unknown_word(&["in", "out"])).prop_map(|(chat, direction)| {
            (
                "get_chat_messages".to_string(),
                json!({"chat": chat, "direction": direction}),
            )
        }),
        ("[ -~]{0,24}", bad_count()).prop_map(|(query, limit)| {
            (
                "search_messages".to_string(),
                json!({"query": query, "limit": limit}),
            )
        }),
        bad_count().prop_map(|limit| ("list_contacts".to_string(), json!({"limit": limit}))),
        unknown_word(&[
            "counts",
            "by_hour",
            "by_weekday",
            "by_month",
            "reply_time",
            "starters",
        ])
        .prop_map(|metric| ("get_stats".to_string(), json!({"metrics": [metric]}))),
        unknown_word(&["chat", "contact"])
            .prop_map(|group| ("get_stats".to_string(), json!({"group_by": group}))),
        bad_count().prop_map(|top| ("get_stats".to_string(), json!({"top": top}))),
        prop_oneof![
            "[a-z]{1,12}".prop_map(Value::String),
            any::<bool>().prop_map(Value::Bool),
            (1u32..40).prop_map(|number| json!(f64::from(number) + 0.5)),
        ]
        .prop_map(|message_id| {
            (
                "get_message_context".to_string(),
                json!({"message_id": message_id}),
            )
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 24,
        ..ProptestConfig::default()
    })]

    #[test]
    fn malformed_argument_objects_are_audited_once(
        (tool, args) in malformed_call(),
        hash_queries in any::<bool>(),
    ) {
        assert!(rejects(&tool, &args), "{tool} accepted {args}");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let dir = TempDir::new().expect("temp");
            let (server, audit_path) = open_server(dir.path(), hash_queries);
            let mut session = Session::start(server).await;
            let frame = session.call(&tool, &args).await;
            let text = tool_error_text(&frame);
            assert!(text.starts_with(PREFIX), "{text}");
            assert!(
                !text.contains(dir.path().to_str().expect("temp path")),
                "{text}"
            );
            session.shutdown().await;
            let records = audit_records(&audit_path);
            assert_eq!(records.len(), 1, "{records:?}");
            let (raw, record) = &records[0];
            assert_eq!(record.tool, tool, "{raw}");
            assert_eq!(record.count, 0, "{raw}");
            assert_eq!(record.args, audited_args(&args, hash_queries), "{raw}");
        });
    }
}

#[test]
fn stdio_malformed_call_audits_under_a_temp_home() {
    let home = TempDir::new().expect("home");
    let app = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    let missing = home.path().join("missing.sqlite");
    let source = toml_basic_string(&missing.display().to_string());
    fs::write(
        app.join("config.toml"),
        format!("[source]\npath = {source}\n\n[audit]\nenabled = true\nhash_queries = false\n"),
    )
    .expect("config");

    let mut child = KillOnDrop(
        Command::new(cargo_bin("wa-mcp"))
            .arg("serve")
            .env("HOME", home.path())
            .current_dir(home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn serve"),
    );
    let mut stdin = child.0.stdin.take().expect("stdin");
    let stdout = child.0.stdout.take().expect("stdout");
    let stderr = child.0.stderr.take().expect("stderr");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    for request in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"audit","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_messages","arguments":{"query":"lantern","limit":"ten"}}}"#,
    ] {
        writeln!(stdin, "{request}").expect("write");
    }
    stdin.flush().expect("flush");

    let init = next_stdio(&rx);
    assert_eq!(init["id"], 1, "{init}");
    assert!(init.get("error").is_none(), "{init}");
    let called = next_stdio(&rx);
    assert_eq!(called["id"], 2, "{called}");
    let text = tool_error_text(&called);
    let home_text = home.path().display().to_string();
    assert!(text.starts_with(PREFIX), "{text}");
    assert!(text.contains("ten"), "{text}");
    assert!(!text.contains(&home_text), "{text}");
    assert!(!text.contains('/'), "{text}");

    let audit_path = app.join("audit.jsonl");
    let records = audit_records(&audit_path);
    assert_eq!(records.len(), 1, "{records:?}");
    let (raw, record) = &records[0];
    assert_audit_shape(raw, record);
    assert_eq!(record.tool, "search_messages", "{raw}");
    assert_eq!(record.count, 0, "{raw}");
    assert_eq!(
        record.args,
        json!({"query": "lantern", "limit": "ten"}),
        "{raw}"
    );
    assert!(!raw.contains(&home_text), "{raw}");

    drop(stdin);
    let status = wait_for_exit(&mut child.0);
    let err = std::io::read_to_string(stderr).unwrap_or_default();
    assert!(status.success(), "exit {status:?}\n{err}");
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn next_stdio(rx: &std::sync::mpsc::Receiver<std::io::Result<String>>) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let line = rx
            .recv_timeout(remaining)
            .unwrap_or_else(|_| panic!("timed out waiting for stdout"))
            .expect("stdout");
        if line.trim().is_empty() {
            continue;
        }
        return serde_json::from_str(&line)
            .unwrap_or_else(|err| panic!("stdout is not JSON: {line}: {err}"));
    }
}

fn wait_for_exit(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let status = child.wait().expect("wait after kill");
                panic!("serve still running; killed ({status})");
            }
            Err(err) => panic!("wait for serve: {err}"),
        }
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
