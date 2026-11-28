//! Excluded chat and excluded contact, checked on every tool and on `chats`/`search`.
//!
//! Config stores the chat and contact JIDs. Absence checks use the chat's display
//! name and message text, which are not those config strings. `meta.scope` keeps
//! the JIDs verbatim and is not a tool result.

#[allow(dead_code)]
mod support;

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use support::fixture::{Fixture, NewMessage, Options, build, insert_message, open_writer};
use tempfile::TempDir;

/// Group message from the excluded contact. Not written into the config.
const VISIBLE_GROUP_TEXT: &str = "zzqvisibleana";
const FRAME_WAIT: Duration = Duration::from_secs(10);
const EXIT_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
struct Chat {
    pk: i64,
    jid: String,
    partner: String,
    archived: i64,
}

struct Message {
    chat_pk: i64,
    text: Option<String>,
}

struct World {
    _source: TempDir,
    home: TempDir,
    /// Display names and message texts that must not show up on any surface.
    markers: Vec<String>,
    /// Search words that belong only to excluded messages.
    probes: Vec<String>,
    kept_names: Vec<String>,
    visible_names: Vec<String>,
    kept_texts: Vec<String>,
    kept_chats: i64,
    kept_messages: i64,
    contact_jid: String,
    group_name: String,
    direct_name: String,
    excluded_name: String,
}

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Session {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Option<std::sync::mpsc::Receiver<io::Result<String>>>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<String>>,
    next_id: i64,
    calls: Vec<String>,
    frames: Vec<String>,
}

struct Finished {
    code: Option<i32>,
    extra_stdout: Vec<String>,
    stderr: String,
}

#[test]
fn excluded_chat_and_contact_leave_no_trace_on_tools_or_cli() {
    let world = World::prepare();
    let mut session = Session::spawn(world.home.path());
    session.initialize();
    let listed = session.list_tools();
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

    let chats = page_items(
        &mut session,
        "list_chats",
        json!({"include_archived": true, "limit": 200}),
        &world.markers,
    );
    let chat_names = field_strings(&chats, "name");
    assert_eq!(
        chat_names, world.kept_names,
        "list_chats names diverged from the in-scope chats"
    );
    let group_id = id_named(&chats, &world.group_name);

    let messages = page_items(
        &mut session,
        "get_chat_messages",
        json!({"chat": group_id, "limit": 200}),
        &world.markers,
    );
    let message_texts = field_strings(&messages, "text");
    assert_eq!(
        message_texts, world.kept_texts,
        "get_chat_messages dropped a kept message or returned an excluded one"
    );
    let anchor_id = id_with_text(&messages, VISIBLE_GROUP_TEXT);

    let found = page_items(
        &mut session,
        "search_messages",
        json!({"query": VISIBLE_GROUP_TEXT, "limit": 100}),
        &world.markers,
    );
    assert!(
        !found.is_empty(),
        "search_messages missed the excluded contact's group message"
    );
    assert!(
        field_strings(&found, "text")
            .iter()
            .any(|text| text == VISIBLE_GROUP_TEXT),
        "search hit did not include the group message: {found:?}"
    );
    assert_eq!(
        field_strings(&found, "chat_name"),
        vec![world.group_name.clone(); found.len()],
        "search hit a chat other than the group: {found:?}"
    );
    for probe in &world.probes {
        let body = session.call("search_messages", &json!({"query": probe, "limit": 100}));
        let hits = body["items"].as_array().cloned().unwrap_or_default();
        assert!(
            hits.is_empty(),
            "search_messages({probe}) returned excluded text: {body}"
        );
        let rendered = body.to_string();
        assert_absent(&rendered, "search_messages", &world.markers);
        assert!(
            !rendered.contains(probe),
            "search_messages echoed {probe}: {rendered}"
        );
    }

    let context = session.call(
        "get_message_context",
        &json!({"message_id": anchor_id, "before": 50, "after": 50}),
    );
    assert_absent(&context.to_string(), "get_message_context", &world.markers);
    let around = context["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("context messages: {context}"))
        .clone();
    assert_eq!(
        field_strings(&around, "text"),
        world.kept_texts,
        "get_message_context: {context}"
    );

    let contacts = page_items(
        &mut session,
        "list_contacts",
        json!({"limit": 200}),
        &world.markers,
    );
    let contact = contacts
        .iter()
        .find(|item| item["jid"].as_str() == Some(world.contact_jid.as_str()))
        .unwrap_or_else(|| panic!("excluded contact missing from list_contacts: {contacts:?}"));
    let contact_chats = contact["chats"]
        .as_array()
        .unwrap_or_else(|| panic!("contact chats: {contact}"));
    assert_eq!(
        field_strings(contact_chats, "name"),
        vec![world.group_name.clone()],
        "excluded contact still lists the direct chat: {contact}"
    );

    let by_chat = session.call("get_stats", &json!({"group_by": "chat", "top": 50}));
    assert_absent(&by_chat.to_string(), "get_stats chat", &world.markers);
    let stat_chats = stats_chat_names(&by_chat);
    assert!(
        stat_chats.iter().any(|name| name == &world.group_name),
        "get_stats omitted the group: {by_chat}"
    );
    for name in &stat_chats {
        assert!(
            world.kept_names.iter().any(|kept| kept == name),
            "get_stats listed {name}, outside the in-scope chats: {by_chat}"
        );
    }
    let by_contact = session.call("get_stats", &json!({"group_by": "contact", "top": 50}));
    assert_absent(&by_contact.to_string(), "get_stats contact", &world.markers);
    let contact_jids = stats_contact_jids(&by_contact);
    assert!(
        contact_jids.iter().any(|jid| jid == &world.contact_jid),
        "get_stats dropped the excluded contact's group messages: {by_contact}"
    );

    let status = session.call("get_sync_status", &json!({}));
    assert_absent(&status.to_string(), "get_sync_status", &world.markers);
    assert_eq!(
        status["chats"].as_i64(),
        Some(world.kept_chats),
        "get_sync_status chats: {status}"
    );
    assert_eq!(
        status["messages"].as_i64(),
        Some(world.kept_messages),
        "get_sync_status messages: {status}"
    );

    let calls = session.calls.clone();
    let finished = session.finish();
    assert_eq!(finished.code, Some(0), "stderr:\n{}", finished.stderr);
    for line in finished.extra_stdout {
        let frame = parse_frame(&line);
        assert!(frame.get("error").is_none(), "{frame}");
    }
    assert_absent(&finished.stderr, "serve stderr", &world.markers);

    let audit_path = wa_mcp::cli::paths::app_dir_in(world.home.path()).join("audit.jsonl");
    let audit_text = fs::read_to_string(&audit_path).expect("read audit");
    let records = audit_records(&audit_text);
    assert_eq!(
        records.len(),
        calls.len(),
        "one audit line per tool call:\n{audit_text}"
    );
    for (record, tool) in records.iter().zip(&calls) {
        assert_eq!(record["tool"], tool.as_str(), "{record}");
    }
    let mut called = calls;
    byte_sort(&mut called);
    called.dedup();
    assert_eq!(
        called,
        sorted_names([
            "get_chat_messages",
            "get_message_context",
            "get_stats",
            "get_sync_status",
            "list_chats",
            "list_contacts",
            "search_messages",
        ])
    );
    let mut audit_forbidden = world.markers.clone();
    audit_forbidden.extend(world.probes.iter().cloned());
    audit_forbidden.extend(world.kept_texts.iter().cloned());
    audit_forbidden.push(world.group_name.clone());
    audit_forbidden.push(world.direct_name.clone());
    audit_forbidden.push(VISIBLE_GROUP_TEXT.to_string());
    assert_absent(&audit_text, "audit", &audit_forbidden);

    assert_cli(&world);
}

impl World {
    fn prepare() -> Self {
        let source = TempDir::new().expect("fixture dir");
        let fixture = build(
            source.path(),
            &Options {
                messages: 17,
                drop_optional: Vec::new(),
                drop_required: None,
            },
        )
        .expect("fixture");
        let chats = read_chats(&fixture.chat_storage);
        let broadcast = one_chat(&chats, "broadcast", |chat| chat.jid.ends_with("@broadcast"));
        let group = one_chat(&chats, "group", |chat| chat.jid.ends_with("@g.us"));
        let direct = one_chat(&chats, "direct", |chat| {
            chat.archived == 0 && chat.jid.ends_with("@s.whatsapp.net")
        });
        assert_ne!(direct.jid, broadcast.jid);
        assert_ne!(direct.partner, broadcast.partner);
        assert_ne!(direct.partner, group.partner);
        assert_ne!(broadcast.partner, group.partner);
        assert!(
            !broadcast.jid.contains(&broadcast.partner),
            "config JID would collide with the display name"
        );
        let before = read_messages(&fixture.chat_storage);
        assert!(
            before
                .iter()
                .all(|message| message.text.as_deref() != Some(VISIBLE_GROUP_TEXT)),
            "fixture already contains the group marker"
        );
        insert_group_message(&fixture, group.pk, &direct.jid);
        let messages = read_messages(&fixture.chat_storage);
        assert_eq!(
            messages
                .iter()
                .find(|message| message.text.as_deref() == Some(VISIBLE_GROUP_TEXT))
                .map(|message| message.chat_pk),
            Some(group.pk)
        );

        let excluded = |pk| pk == direct.pk || pk == broadcast.pk;
        let secret_texts = texts_where(&messages, |message| excluded(message.chat_pk));
        let mut kept_texts = texts_where(&messages, |message| !excluded(message.chat_pk));
        byte_sort(&mut kept_texts);
        let kept_messages = messages
            .iter()
            .filter(|message| !excluded(message.chat_pk))
            .count();
        let kept: Vec<Chat> = chats
            .iter()
            .filter(|chat| !excluded(chat.pk))
            .cloned()
            .collect();
        let mut kept_names: Vec<String> = kept.iter().map(|chat| chat.partner.clone()).collect();
        byte_sort(&mut kept_names);
        let mut visible_names: Vec<String> = kept
            .iter()
            .filter(|chat| chat.archived == 0)
            .map(|chat| chat.partner.clone())
            .collect();
        byte_sort(&mut visible_names);
        let mut markers = secret_texts.clone();
        markers.push(broadcast.partner.clone());
        markers.push(broadcast.jid.clone());
        byte_sort(&mut markers);
        markers.dedup();
        let probes = probes_of(&secret_texts, &kept_texts, &kept_names);
        assert!(
            !secret_texts.is_empty(),
            "excluded chats have no message text"
        );
        assert!(
            kept_texts.iter().any(|text| text == VISIBLE_GROUP_TEXT),
            "group marker was not kept: {kept_texts:?}"
        );
        assert!(!probes.is_empty(), "no excluded word to search for");
        assert!(!visible_names.is_empty(), "no visible chat");
        for marker in &markers {
            assert!(!marker.is_empty(), "empty marker");
            assert_ne!(marker, &direct.jid);
            assert_ne!(marker, &group.partner);
            assert_ne!(marker, VISIBLE_GROUP_TEXT);
            for text in &kept_texts {
                assert!(
                    !text.contains(marker),
                    "kept text {text:?} contains marker {marker:?}"
                );
            }
            for name in &kept_names {
                assert!(
                    !name.contains(marker),
                    "kept chat {name:?} contains marker {marker:?}"
                );
            }
        }

        let home = TempDir::new().expect("home");
        install_preferences(home.path(), &fixture.preferences);
        write_config(home.path(), &fixture, &broadcast.jid, &direct.jid);
        let config =
            fs::read_to_string(wa_mcp::cli::paths::app_dir_in(home.path()).join("config.toml"))
                .expect("read config");
        assert!(config.contains(&broadcast.jid), "{config}");
        assert!(config.contains(&direct.jid), "{config}");
        assert!(
            !config.contains(&broadcast.partner),
            "config stores the display name:\n{config}"
        );
        assert!(
            !config.contains(&direct.partner),
            "config stores the contact's display name:\n{config}"
        );
        for text in &secret_texts {
            assert!(
                !config.contains(text),
                "config stores message text:\n{config}"
            );
        }
        let synced = run(home.path(), &["sync"]);
        assert_eq!(
            synced.code, 0,
            "sync failed\nstdout:\n{}\nstderr:\n{}",
            synced.stdout, synced.stderr
        );
        assert_absent(&synced.stdout, "sync stdout", &markers);
        assert_absent(&synced.stderr, "sync stderr", &markers);

        Self {
            _source: source,
            home,
            markers,
            probes,
            kept_names,
            visible_names,
            kept_texts,
            kept_chats: i64::try_from(kept.len()).expect("chat count"),
            kept_messages: i64::try_from(kept_messages).expect("message count"),
            contact_jid: direct.jid,
            group_name: group.partner,
            direct_name: direct.partner,
            excluded_name: broadcast.partner,
        }
    }
}

fn assert_cli(world: &World) {
    let home = world.home.path();
    let chats_json = run(home, &["chats", "--json"]);
    assert_eq!(chats_json.code, 0, "stderr:\n{}", chats_json.stderr);
    assert_eq!(
        field_strings(&json_lines(&chats_json.stdout), "name"),
        world.visible_names,
        "chats --json:\n{}",
        chats_json.stdout
    );
    assert_absent(&chats_json.stdout, "chats --json", &world.markers);
    assert!(
        !chats_json.stdout.contains(&world.direct_name),
        "chats --json lists the direct chat:\n{}",
        chats_json.stdout
    );

    let chats_table = run(home, &["chats"]);
    assert_eq!(chats_table.code, 0, "stderr:\n{}", chats_table.stderr);
    for name in &world.visible_names {
        assert!(
            chats_table.stdout.contains(name),
            "chats table omitted {name}:\n{}",
            chats_table.stdout
        );
    }
    assert_absent(&chats_table.stdout, "chats table", &world.markers);
    assert!(
        !chats_table.stdout.contains(&world.direct_name),
        "chats table lists the direct chat:\n{}",
        chats_table.stdout
    );

    for name in [&world.direct_name, &world.excluded_name] {
        let queried = run(home, &["chats", "--query", name, "--json"]);
        assert_eq!(queried.code, 0, "stderr:\n{}", queried.stderr);
        assert!(
            queried.stdout.is_empty(),
            "chats --query {name} returned rows:\n{}",
            queried.stdout
        );
        assert_absent(&queried.stdout, "chats --query", &world.markers);
        assert_absent(&queried.stderr, "chats --query stderr", &world.markers);
    }
    let group_query = run(home, &["chats", "--query", &world.group_name, "--json"]);
    assert_eq!(group_query.code, 0, "stderr:\n{}", group_query.stderr);
    assert_eq!(
        field_strings(&json_lines(&group_query.stdout), "name"),
        vec![world.group_name.clone()]
    );

    let found = run(home, &["search", "--json", VISIBLE_GROUP_TEXT]);
    assert_eq!(found.code, 0, "stderr:\n{}", found.stderr);
    let hits = json_lines(&found.stdout);
    assert!(!hits.is_empty(), "search --json missed the group message");
    assert_eq!(
        field_strings(&hits, "chat_name"),
        vec![world.group_name.clone(); hits.len()]
    );
    assert!(
        hits.iter()
            .any(|hit| hit["message"]["text"].as_str() == Some(VISIBLE_GROUP_TEXT)),
        "search --json:\n{}",
        found.stdout
    );
    assert_absent(&found.stdout, "search --json", &world.markers);
    let found_table = run(home, &["search", VISIBLE_GROUP_TEXT]);
    assert_eq!(found_table.code, 0, "stderr:\n{}", found_table.stderr);
    assert!(
        found_table.stdout.contains(VISIBLE_GROUP_TEXT),
        "search table:\n{}",
        found_table.stdout
    );
    assert!(
        found_table.stdout.contains(&world.group_name),
        "search table:\n{}",
        found_table.stdout
    );
    assert_absent(&found_table.stdout, "search table", &world.markers);

    for probe in &world.probes {
        let json_out = run(home, &["search", "--json", probe]);
        assert_eq!(
            json_out.code, 0,
            "probe {probe} stderr:\n{}",
            json_out.stderr
        );
        assert!(
            json_lines(&json_out.stdout).is_empty(),
            "search --json {probe}:\n{}",
            json_out.stdout
        );
        assert_absent(&json_out.stdout, "search --json probe", &world.markers);
        assert!(
            !json_out.stdout.contains(probe),
            "search --json echoed {probe}:\n{}",
            json_out.stdout
        );
        let table = run(home, &["search", probe]);
        assert_eq!(table.code, 0, "probe {probe} stderr:\n{}", table.stderr);
        assert_absent(&table.stdout, "search table probe", &world.markers);
        assert!(
            !table.stdout.contains(probe),
            "search table echoed {probe}:\n{}",
            table.stdout
        );
    }
}

fn probes_of(secret_texts: &[String], kept_texts: &[String], kept_names: &[String]) -> Vec<String> {
    let mut probes = Vec::new();
    for text in secret_texts {
        for word in text.split(|ch: char| !ch.is_ascii_alphanumeric()) {
            if word.len() < 4 {
                continue;
            }
            let word = word.to_ascii_lowercase();
            let blocked = kept_texts
                .iter()
                .chain(kept_names.iter())
                .any(|kept| kept.to_ascii_lowercase().contains(&word))
                || VISIBLE_GROUP_TEXT.contains(&word);
            if !blocked {
                probes.push(word);
            }
        }
    }
    byte_sort(&mut probes);
    probes.dedup();
    probes
}

fn texts_where(messages: &[Message], pred: impl Fn(&Message) -> bool) -> Vec<String> {
    messages
        .iter()
        .filter(|message| pred(message))
        .filter_map(|message| message.text.clone())
        .filter(|text| !text.is_empty())
        .collect()
}

fn one_chat(chats: &[Chat], label: &str, pred: impl Fn(&Chat) -> bool) -> Chat {
    let matched: Vec<Chat> = chats.iter().filter(|chat| pred(chat)).cloned().collect();
    assert_eq!(matched.len(), 1, "{label}: {matched:?}");
    matched.into_iter().next().expect(label)
}

fn insert_group_message(fixture: &Fixture, chat_pk: i64, from_jid: &str) {
    let conn = open_writer(fixture).expect("open fixture");
    insert_message(
        &conn,
        &NewMessage {
            chat_pk,
            text: Some(VISIBLE_GROUP_TEXT.to_string()),
            is_from_me: false,
            cocoa_date: 721_800_000.0,
            from_jid: Some(from_jid.to_string()),
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .unwrap_or_else(|err| panic!("insert group message: {err}"));
}

fn read_chats(database: &Path) -> Vec<Chat> {
    let conn = open_read(database);
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZCONTACTJID\", \"ZPARTNERNAME\", \"ZARCHIVED\" \
             FROM \"ZWACHATSESSION\" ORDER BY \"Z_PK\"",
        )
        .expect("chats");
    let rows = stmt
        .query_map([], |row| {
            Ok(Chat {
                pk: row.get(0)?,
                jid: row.get(1)?,
                partner: row.get(2)?,
                archived: row.get(3)?,
            })
        })
        .expect("chat rows");
    let mut chats = Vec::new();
    for row in rows {
        chats.push(row.expect("chat row"));
    }
    chats
}

fn read_messages(database: &Path) -> Vec<Message> {
    let conn = open_read(database);
    let mut stmt = conn
        .prepare("SELECT \"ZCHATSESSION\", \"ZTEXT\" FROM \"ZWAMESSAGE\" ORDER BY \"Z_PK\"")
        .expect("messages");
    let rows = stmt
        .query_map([], |row| {
            Ok(Message {
                chat_pk: row.get(0)?,
                text: row.get(1)?,
            })
        })
        .expect("message rows");
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.expect("message row"));
    }
    messages
}

fn open_read(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", path.display()))
}

fn write_config(home: &Path, fixture: &Fixture, chat_jid: &str, contact_jid: &str) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic(&fixture.chat_storage.display().to_string());
    let text = format!(
        "[source]\npath = {path}\n\n[scope]\nmode = \"all\"\nexclude_chats = [{}]\nexclude_contacts = [{}]\nallow_chats = []\n\n[audit]\nenabled = true\nhash_queries = true\n",
        toml_basic(chat_jid),
        toml_basic(contact_jid),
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

fn run(home: &Path, args: &[&str]) -> Ran {
    let output = Command::new(cargo_bin("wa-mcp"))
        .args(args)
        .env("HOME", home)
        .current_dir(home)
        .output()
        .expect("spawn wa-mcp");
    Ran {
        code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8(output.stdout).expect("stdout utf-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr utf-8"),
    }
}

fn toml_basic(value: &str) -> String {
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

fn assert_absent(surface: &str, label: &str, markers: &[String]) {
    for marker in markers {
        assert!(
            !surface.contains(marker),
            "{label} contains {marker:?}:\n{surface}"
        );
    }
}

fn field_strings(items: &[Value], key: &str) -> Vec<String> {
    let mut values = Vec::new();
    for item in items {
        collect_field(item, key, &mut values);
    }
    byte_sort(&mut values);
    values
}

fn collect_field(value: &Value, key: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (field, child) in map {
                if field == key
                    && let Some(text) = child.as_str()
                {
                    out.push(text.to_string());
                }
                collect_field(child, key, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_field(item, key, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn id_named(items: &[Value], name: &str) -> i64 {
    let ids: Vec<i64> = items
        .iter()
        .filter(|item| item["name"].as_str() == Some(name))
        .filter_map(|item| item["id"].as_i64())
        .collect();
    assert_eq!(ids.len(), 1, "{name}: {items:?}");
    ids[0]
}

fn id_with_text(items: &[Value], text: &str) -> i64 {
    let ids: Vec<i64> = items
        .iter()
        .filter(|item| item["text"].as_str() == Some(text))
        .filter_map(|item| item["id"].as_i64())
        .collect();
    assert_eq!(ids.len(), 1, "{text}: {items:?}");
    ids[0]
}

fn stats_chat_names(stats: &Value) -> Vec<String> {
    let groups = stats["groups"]
        .as_array()
        .unwrap_or_else(|| panic!("stats groups: {stats}"));
    let mut names = Vec::new();
    for group in groups {
        if let Some(name) = group["key"]["chat"]["name"].as_str() {
            names.push(name.to_string());
        }
    }
    byte_sort(&mut names);
    names
}

fn stats_contact_jids(stats: &Value) -> Vec<String> {
    let groups = stats["groups"]
        .as_array()
        .unwrap_or_else(|| panic!("stats groups: {stats}"));
    let mut jids = Vec::new();
    for group in groups {
        if let Some(jid) = group["key"]["contact"]["jid"].as_str() {
            jids.push(jid.to_string());
        }
    }
    byte_sort(&mut jids);
    jids
}

fn page_items(
    session: &mut Session,
    name: &str,
    mut args: Value,
    markers: &[String],
) -> Vec<Value> {
    let mut items = Vec::new();
    let mut seen = Vec::new();
    for _ in 0..20 {
        let body = session.call(name, &args);
        assert_absent(&body.to_string(), name, markers);
        let page = body["items"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("{name} items: {body}"));
        items.extend(page);
        match body.get("next_cursor").and_then(Value::as_str) {
            Some(cursor) if !cursor.is_empty() => {
                assert!(
                    !seen.iter().any(|previous: &String| previous == cursor),
                    "{name} repeated cursor {cursor}"
                );
                seen.push(cursor.to_string());
                args["cursor"] = json!(cursor);
            }
            _ => return items,
        }
    }
    panic!("{name} did not finish paging");
}

fn byte_sort(values: &mut [String]) {
    values.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
}

fn json_lines(stdout: &str) -> Vec<Value> {
    if stdout.is_empty() {
        return Vec::new();
    }
    assert!(
        stdout.ends_with('\n') && !stdout.starts_with('['),
        "expected JSON lines:\n{stdout}"
    );
    stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("{line}: {err}")))
        .collect()
}

fn audit_records(text: &str) -> Vec<Value> {
    if text.is_empty() {
        return Vec::new();
    }
    assert!(
        text.ends_with('\n'),
        "audit line is not terminated: {text:?}"
    );
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("audit {line}: {err}")))
        .collect()
}

fn tool_names(frame: &Value) -> Vec<String> {
    let tools = frame["result"]["tools"].as_array().expect("tools");
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name").to_string())
        .collect();
    byte_sort(&mut names);
    names
}

fn sorted_names<const N: usize>(names: [&str; N]) -> Vec<String> {
    let mut names: Vec<String> = names.into_iter().map(str::to_string).collect();
    byte_sort(&mut names);
    names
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

fn tool_body(frame: &Value) -> Value {
    assert!(frame.get("error").is_none(), "error frame: {frame}");
    let result = &frame["result"];
    assert_ne!(result["isError"], true, "tool error: {result}");
    let blocks = result["content"].as_array().expect("content");
    assert_eq!(blocks.len(), 1, "{result}");
    assert_eq!(blocks[0]["type"], "text", "{result}");
    let text = blocks[0]["text"].as_str().expect("text block");
    serde_json::from_str(text).unwrap_or_else(|err| panic!("tool text is not JSON: {text}: {err}"))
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
            next_id: 1,
            calls: Vec::new(),
            frames: Vec::new(),
        }
    }

    fn initialize(&mut self) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "privacy-tools", "version": "0"}
            }
        }));
        let initialized = self.recv_frame();
        assert_eq!(initialized["id"], self.next_id, "{initialized}");
        assert!(initialized.get("error").is_none(), "{initialized}");
        assert_eq!(
            initialized["result"]["serverInfo"]["name"], "wa-mcp",
            "{initialized}"
        );
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    fn list_tools(&mut self) -> Value {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": "tools/list",
            "params": {}
        }));
        let listed = self.recv_frame();
        assert_eq!(listed["id"], self.next_id, "{listed}");
        self.next_id += 1;
        listed
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": args}
        }));
        let frame = self.recv_frame();
        assert_eq!(frame["id"], id, "{frame}");
        self.calls.push(name.to_string());
        tool_body(&frame)
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").expect("write frame");
        stdin.flush().expect("flush frame");
    }

    fn recv_frame(&mut self) -> Value {
        let lines = self.lines.as_ref().expect("stdout open");
        let line = match lines.recv_timeout(FRAME_WAIT) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => panic!("stdout read failed: {err}\nstderr:\n{}", self.stderr()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for a frame\nstderr:\n{}", self.stderr())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("stdout closed before a frame\nstderr:\n{}", self.stderr())
            }
        };
        let value = parse_frame(&line);
        self.frames.push(line);
        value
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
