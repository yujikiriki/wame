#[allow(dead_code)]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use support::fixture::{Options, build};
use tempfile::TempDir;
use time::{Date, OffsetDateTime, UtcOffset};

const COCOA_UNIX_OFFSET: f64 = 978_307_200.0;
const MISSING_INDEX: &str = "The index has not been built yet. Run: wa-mcp sync";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Indexed {
    _source: TempDir,
    home: TempDir,
    database: PathBuf,
    contacts: PathBuf,
}

struct SourceChat {
    pk: i64,
    name: String,
    kind: String,
    archived: bool,
    messages: i64,
    last_unix: Option<i64>,
}

struct SourceMessage {
    pk: i64,
    chat: i64,
    text: Option<String>,
    from_me: bool,
    cocoa: f64,
    from_jid: Option<String>,
    kind_code: Option<i64>,
    parent: Option<i64>,
    media_path: Option<String>,
    media_size: Option<i64>,
}

#[test]
fn missing_index_names_sync() {
    let home = TempDir::new().expect("home");

    for args in [vec!["chats"], vec!["search", "reunión"]] {
        let ran = run(home.path(), &args);
        assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
        assert_eq!(ran.stderr.trim(), MISSING_INDEX);
        assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
        assert!(
            !ran.stderr.contains("index.db"),
            "stderr names a path:\n{}",
            ran.stderr
        );
    }
}

#[test]
fn garbage_index_names_a_full_sync() {
    let home = TempDir::new().expect("home");
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    fs::write(dir.join("index.db"), b"not a sqlite database").expect("garbage");

    let ran = run(home.path(), &["chats"]);

    assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("The index is unreadable ("),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("Run: wa-mcp sync --full"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        !ran.stderr
            .contains(home.path().to_str().expect("utf-8 home")),
        "stderr contains a path:\n{}",
        ran.stderr
    );
    assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
}

#[test]
fn empty_index_names_sync() {
    let home = TempDir::new().expect("home");
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    fs::write(dir.join("index.db"), b"").expect("empty index");

    let ran = run(home.path(), &["search", "hola"]);

    assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
    assert_eq!(ran.stderr.trim(), MISSING_INDEX);
    assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
}

#[test]
fn query_failure_names_a_full_sync() {
    let home = TempDir::new().expect("home");
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    let conn = Connection::open(dir.join("index.db")).expect("index");
    conn.pragma_update(None, "journal_mode", "WAL")
        .expect("wal");
    conn.execute_batch(&format!(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO meta (key, value) VALUES ('schema_version', '{}');",
        wa_mcp::index::schema::SCHEMA_VERSION
    ))
    .expect("schema version only");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    drop(conn);

    let ran = run(home.path(), &["chats"]);

    assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("The index is unreadable ("),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("Run: wa-mcp sync --full"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        !ran.stderr
            .contains(home.path().to_str().expect("utf-8 home")),
        "stderr contains a path:\n{}",
        ran.stderr
    );
}

#[test]
fn bad_search_bound_names_the_accepted_format() {
    let indexed = synced(1);

    let ran = run(
        indexed.home(),
        &["search", "reunión", "--after", "yesterday"],
    );

    assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
    assert_eq!(
        ran.stderr.trim(),
        "after must be YYYY-MM-DD or an ISO 8601 timestamp"
    );
    assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
}

#[test]
fn older_index_names_a_full_sync() {
    let indexed = synced(1);
    let index = wa_mcp::cli::paths::app_dir_in(indexed.home()).join("index.db");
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

    let ran = run(indexed.home(), &["chats", "--json"]);

    assert_eq!(ran.code, 1, "stdout:\n{}", ran.stdout);
    assert!(
        ran.stderr.contains('9') && ran.stderr.contains("wa-mcp sync --full"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
}

#[test]
fn chats_json_lists_unarchived_chats_with_iso_times() {
    let indexed = synced(12);
    let expected = visible_chats(&indexed, None);
    assert!(
        expected.iter().any(|chat| chat.last_unix.is_none()),
        "broadcast chat should have no messages yet"
    );

    let ran = run(indexed.home(), &["chats", "--json"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let rows = json_lines(&ran.stdout);
    assert_eq!(rows.len(), expected.len());
    for (row, chat) in rows.iter().zip(&expected) {
        assert_chat(row, chat);
    }
    assert!(rows.last().unwrap()["last_message_at"].is_null());
}

#[test]
fn chats_table_shows_the_same_chats() {
    let indexed = synced(12);
    let expected = visible_chats(&indexed, None);

    let ran = run(indexed.home(), &["chats"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let rows = table_rows(&ran.stdout);
    assert_eq!(
        rows[0],
        [
            "id",
            "name",
            "kind",
            "last_message_at",
            "message_count",
            "archived"
        ]
    );
    let body: Vec<Vec<String>> = expected.iter().map(chat_cells).collect();
    assert_eq!(rows[1..], body, "table:\n{}", ran.stdout);
}

#[test]
fn chats_query_matches_ascii_case_only() {
    let indexed = synced(12);

    let ana = run(indexed.home(), &["chats", "--query", "ana", "--json"]);
    assert_eq!(ana.code, 0, "stderr:\n{}", ana.stderr);
    assert_names(
        &json_lines(&ana.stdout),
        &visible_chats(&indexed, Some("ana")),
    );

    let accent = run(indexed.home(), &["chats", "--query", "Pérez", "--json"]);
    assert_eq!(accent.code, 0, "stderr:\n{}", accent.stderr);
    assert_names(
        &json_lines(&accent.stdout),
        &visible_chats(&indexed, Some("Pérez")),
    );

    let folded = run(indexed.home(), &["chats", "--query", "perez", "--json"]);
    assert_eq!(folded.code, 0, "stderr:\n{}", folded.stderr);
    assert!(
        json_lines(&folded.stdout).is_empty(),
        "accent was folded:\n{}",
        folded.stdout
    );

    let archived = run(indexed.home(), &["chats", "--query", "Archivado", "--json"]);
    assert_eq!(archived.code, 0, "stderr:\n{}", archived.stderr);
    assert!(
        json_lines(&archived.stdout).is_empty(),
        "archived chat matched:\n{}",
        archived.stdout
    );
}

#[test]
fn search_json_finds_reunion_with_and_without_the_accent() {
    let indexed = synced(17);
    let message = source_message(&indexed, "La reunión es mañana 👍");
    let name = address_book_name(&indexed, message.from_jid.as_deref().unwrap());

    for query in ["reunión", "reunion"] {
        let ran = run(indexed.home(), &["search", query, "--json"]);
        assert_eq!(ran.code, 0, "{query} stderr:\n{}", ran.stderr);
        assert!(ran.stderr.is_empty(), "{query} stderr:\n{}", ran.stderr);
        let hits = json_lines(&ran.stdout);
        assert_eq!(hits.len(), 1, "{query} hits:\n{}", ran.stdout);
        assert_hit(&hits[0], &message, Some(name.as_str()));
        let snippet = hits[0]["snippet"].as_str().unwrap();
        assert!(
            snippet.contains('[') && snippet.contains(']'),
            "snippet {snippet}"
        );
    }
}

#[test]
fn search_table_shows_iso_time_chat_and_text() {
    let indexed = synced(17);
    let message = source_message(&indexed, "La reunión es mañana 👍");
    let chat = chat_name(&indexed, message.chat);
    let sender = address_book_name(&indexed, message.from_jid.as_deref().expect("sender"));
    let snippet = index_snippet(indexed.home(), message.pk, "reunión");

    let ran = run(indexed.home(), &["search", "reunión"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let rows = table_rows(&ran.stdout);
    assert_eq!(
        rows[0],
        ["ts", "chat", "sender", "direction", "kind", "snippet"]
    );
    assert_eq!(
        rows[1..],
        [vec![
            format_iso(unix_from_cocoa(message.cocoa)),
            chat,
            sender,
            "in".to_string(),
            kind_for(message.kind_code).to_string(),
            snippet,
        ]],
        "table:\n{}",
        ran.stdout
    );
}

#[test]
fn table_cells_replace_control_characters() {
    let indexed = synced(4);
    let payload = "\u{1b}[31m\u{1b}]0;x\u{7}\r\t\u{9b}";
    let index = wa_mcp::cli::paths::app_dir_in(indexed.home()).join("index.db");
    {
        let conn = wa_mcp::index::open_writer(&index).expect("writer");
        let jid: String = conn
            .query_row(
                "SELECT jid FROM person WHERE name = 'Ana Pérez'",
                [],
                |row| row.get(0),
            )
            .expect("Ana");
        let name = format!("Ada{payload}");
        let sender = format!("Bea{payload}");
        let text = format!("plainword{payload}");
        let chat_id: i64 = conn
            .query_row("SELECT id FROM chat WHERE name = 'Ana Pérez'", [], |row| {
                row.get(0)
            })
            .expect("Ana chat");
        let renamed = conn
            .execute(
                "UPDATE chat SET name = ?1 WHERE id = ?2",
                params![name, chat_id],
            )
            .expect("rename chat");
        assert_eq!(renamed, 1);
        let renamed = conn
            .execute(
                "UPDATE person SET name = ?1 WHERE jid = ?2",
                params![sender, jid],
            )
            .expect("rename sender");
        assert_eq!(renamed, 1);
        conn.execute(
            "INSERT INTO message ( \
                id, chat_id, ts, sender_jid, outgoing, kind, text, deleted \
             ) VALUES (777001, ?1, 1700000600, ?2, 0, 'text', ?3, 0)",
            params![chat_id, jid, text],
        )
        .expect("marked message");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
    }

    let table = run(indexed.home(), &["search", "plainword"]);
    assert_eq!(table.code, 0, "stderr:\n{}", table.stderr);
    assert_no_controls(&table.stdout);
    assert!(
        table.stdout.contains('\u{FFFD}'),
        "controls were dropped instead of replaced:\n{}",
        table.stdout
    );

    let chats = run(indexed.home(), &["chats"]);
    assert_eq!(chats.code, 0, "stderr:\n{}", chats.stderr);
    assert_no_controls(&chats.stdout);

    let json = run(indexed.home(), &["search", "plainword", "--json"]);
    assert_eq!(json.code, 0, "stderr:\n{}", json.stderr);
    assert!(
        json.stdout.contains("\\u001b"),
        "json hid the control character:\n{}",
        json.stdout
    );
    assert!(
        !json
            .stdout
            .chars()
            .any(|ch| matches!(ch, '\u{1b}' | '\u{7}' | '\r')),
        "json left an escaped control raw:\n{}",
        json.stdout
    );
}

#[test]
fn search_filters_by_chat_and_by_date() {
    let indexed = synced(17);
    let reunion = source_message(&indexed, "La reunión es mañana 👍");
    let grupo = source_message(&indexed, "hola grupo");
    let familia = chat_name(&indexed, grupo.chat);
    let iso = format_iso(unix_from_cocoa(reunion.cocoa));
    let after_hit = format_iso(unix_from_cocoa(reunion.cocoa) + 1);
    let day = format_date(local_date(unix_from_cocoa(reunion.cocoa)));

    let by_name = run(
        indexed.home(),
        &["search", "grupo", "--chat", &familia, "--json"],
    );
    assert_eq!(by_name.code, 0, "stderr:\n{}", by_name.stderr);
    let hits = json_lines(&by_name.stdout);
    assert_eq!(hits.len(), 1, "hits:\n{}", by_name.stdout);
    assert_eq!(hits[0]["message"]["id"], grupo.pk);
    assert_eq!(hits[0]["message"]["chat_name"], familia);

    let by_id = run(
        indexed.home(),
        &[
            "search",
            "grupo",
            "--chat",
            &grupo.chat.to_string(),
            "--json",
        ],
    );
    assert_eq!(by_id.code, 0, "stderr:\n{}", by_id.stderr);
    assert_eq!(json_lines(&by_id.stdout).len(), 1);

    let other = run(
        indexed.home(),
        &["search", "grupo", "--chat", "Ana Pérez", "--json"],
    );
    assert_eq!(other.code, 0, "stderr:\n{}", other.stderr);
    assert!(
        json_lines(&other.stdout).is_empty(),
        "other chat leaked:\n{}",
        other.stdout
    );

    let included = run(
        indexed.home(),
        &["search", "reunión", "--after", &iso, "--json"],
    );
    assert_eq!(included.code, 0, "stderr:\n{}", included.stderr);
    assert_eq!(json_lines(&included.stdout).len(), 1, "{}", included.stdout);

    let on_that_day = run(
        indexed.home(),
        &["search", "reunión", "--after", &day, "--json"],
    );
    assert_eq!(on_that_day.code, 0, "stderr:\n{}", on_that_day.stderr);
    assert_eq!(
        json_lines(&on_that_day.stdout).len(),
        1,
        "{}",
        on_that_day.stdout
    );

    let excluded = run(
        indexed.home(),
        &["search", "reunión", "--before", &iso, "--json"],
    );
    assert_eq!(excluded.code, 0, "stderr:\n{}", excluded.stderr);
    assert!(
        json_lines(&excluded.stdout).is_empty(),
        "before was inclusive:\n{}",
        excluded.stdout
    );

    let later = run(
        indexed.home(),
        &["search", "reunión", "--after", &after_hit, "--json"],
    );
    assert_eq!(later.code, 0, "stderr:\n{}", later.stderr);
    assert!(
        json_lines(&later.stdout).is_empty(),
        "after was not exclusive of the next second:\n{}",
        later.stdout
    );
}

#[test]
fn search_unknown_or_ambiguous_chat_names_the_fix() {
    let indexed = synced(12);

    let unknown = run(indexed.home(), &["search", "hola", "--chat", "Nadie"]);
    assert_eq!(unknown.code, 1, "stdout:\n{}", unknown.stdout);
    assert_eq!(
        unknown.stderr.trim(),
        "No chat matches 'Nadie'. Use list_chats to browse."
    );

    let ambiguous = run(indexed.home(), &["search", "hola", "--chat", "A"]);
    assert_eq!(ambiguous.code, 1, "stdout:\n{}", ambiguous.stdout);
    assert_eq!(
        ambiguous.stderr.trim(),
        "No chat matches 'A'. Candidates: Ana Pérez, Archivado. Use list_chats to browse."
    );
}

#[test]
fn search_json_renders_media_reply_and_me() {
    let indexed = synced(17);
    let foto = source_message(&indexed, "foto del parque");
    let respuesta = source_message(&indexed, "respuesta");
    let aviso = source_message(&indexed, "aviso");

    let foto_ran = run(indexed.home(), &["search", "foto", "--json"]);
    assert_eq!(foto_ran.code, 0, "stderr:\n{}", foto_ran.stderr);
    let foto_hits = json_lines(&foto_ran.stdout);
    assert_eq!(foto_hits.len(), 1, "{}", foto_ran.stdout);
    assert_hit(&foto_hits[0], &foto, None);
    let file_name = foto.media_path.as_deref().unwrap();
    let file_name = file_name.rsplit(['/', '\\']).next().unwrap();
    assert_eq!(foto_hits[0]["message"]["media"]["name"], file_name);
    assert_eq!(
        foto_hits[0]["message"]["media"]["size"],
        foto.media_size.unwrap()
    );

    let reply_ran = run(indexed.home(), &["search", "respuesta", "--json"]);
    assert_eq!(reply_ran.code, 0, "stderr:\n{}", reply_ran.stderr);
    let reply_hits = json_lines(&reply_ran.stdout);
    assert_eq!(reply_hits.len(), 1, "{}", reply_ran.stdout);
    assert_eq!(reply_hits[0]["message"]["sender"], "me");
    assert_eq!(reply_hits[0]["message"]["direction"], "out");
    assert_eq!(
        reply_hits[0]["message"]["reply_to"],
        respuesta.parent.unwrap()
    );

    let aviso_ran = run(indexed.home(), &["search", "aviso", "--json"]);
    assert_eq!(aviso_ran.code, 0, "stderr:\n{}", aviso_ran.stderr);
    let aviso_hits = json_lines(&aviso_ran.stdout);
    assert_eq!(aviso_hits.len(), 1, "{}", aviso_ran.stdout);
    assert_hit(&aviso_hits[0], &aviso, None);
    assert_eq!(
        aviso_hits[0]["message"]["chat_name"],
        chat_name(&indexed, aviso.chat)
    );

    let deleted_text = "borrado-marca";
    insert_deleted_hit(
        &wa_mcp::cli::paths::app_dir_in(indexed.home()).join("index.db"),
        deleted_text,
    );
    let deleted_ran = run(indexed.home(), &["search", deleted_text, "--json"]);
    assert_eq!(deleted_ran.code, 0, "stderr:\n{}", deleted_ran.stderr);
    let deleted_hits = json_lines(&deleted_ran.stdout);
    assert_eq!(deleted_hits.len(), 1, "{}", deleted_ran.stdout);
    assert_eq!(deleted_hits[0]["message"]["deleted"], true);
    assert_eq!(deleted_hits[0]["message"]["text"], deleted_text);
    assert_eq!(deleted_hits[0]["message"]["direction"], "in");
}

#[test]
fn stray_punctuation_is_not_a_syntax_error() {
    let indexed = synced(4);

    let ran = run(indexed.home(), &["search", "(", "--json"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    let _ = json_lines(&ran.stdout);
}

#[test]
fn results_continue_past_a_single_page() {
    let indexed = synced(4);
    let index = wa_mcp::cli::paths::app_dir_in(indexed.home()).join("index.db");
    let chat_names = insert_page_chats(&index);
    let phrase_hits = insert_page_hits(&index);

    let chats = run(indexed.home(), &["chats", "--query", "Zedpage", "--json"]);
    assert_eq!(chats.code, 0, "stderr:\n{}", chats.stderr);
    let listed: BTreeSet<_> = json_lines(&chats.stdout)
        .into_iter()
        .map(|row| row["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(listed, chat_names);
    assert!(!listed.contains("Zedpage hidden"));

    let search = run(indexed.home(), &["search", "uniquephrase", "--json"]);
    assert_eq!(search.code, 0, "stderr:\n{}", search.stderr);
    let found: BTreeSet<_> = json_lines(&search.stdout)
        .into_iter()
        .map(|row| row["message"]["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(found, phrase_hits);
    assert!(found.len() > 100, "only {} hits", found.len());
}

fn chat_cells(chat: &SourceChat) -> Vec<String> {
    vec![
        chat.pk.to_string(),
        chat.name.clone(),
        chat.kind.clone(),
        match chat.last_unix {
            Some(ts) => format_iso(ts),
            None => String::new(),
        },
        chat.messages.to_string(),
        "false".to_string(),
    ]
}

fn table_rows(stdout: &str) -> Vec<Vec<String>> {
    stdout
        .lines()
        .filter(|line| {
            let mut chars = line.trim().chars();
            chars.next() == Some('|') && !matches!(chars.next(), Some('-' | '=' | '+'))
        })
        .map(|line| {
            let mut cells: Vec<String> = line
                .split('|')
                .map(|cell| cell.trim().to_string())
                .collect();
            if cells.first().is_some_and(String::is_empty) {
                cells.remove(0);
            }
            if cells.last().is_some_and(String::is_empty) {
                cells.pop();
            }
            cells
        })
        .collect()
}

fn index_snippet(home: &Path, message_id: i64, query: &str) -> String {
    let path = wa_mcp::cli::paths::app_dir_in(home).join("index.db");
    let conn = open_read(&path);
    let match_expr = wa_mcp::index::fts_query::expression(query);
    conn.query_row(
        "SELECT snippet(message_fts, 0, '[', ']', '…', 12) \
         FROM message_fts WHERE message_fts MATCH ?1 AND rowid = ?2",
        params![match_expr, message_id],
        |row| row.get(0),
    )
    .unwrap_or_else(|err| panic!("snippet {message_id}: {err}"))
}

fn assert_no_controls(stdout: &str) {
    assert!(
        !stdout
            .chars()
            .any(|ch| matches!(ch, '\u{1b}' | '\u{7}' | '\r' | '\t' | '\u{9b}')),
        "control character in output:\n{stdout:?}"
    );
}

fn assert_names(rows: &[Value], expected: &[SourceChat]) {
    let listed: BTreeSet<_> = rows
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_string())
        .collect();
    let wanted: BTreeSet<_> = expected.iter().map(|chat| chat.name.clone()).collect();
    assert_eq!(listed, wanted);
}

fn assert_chat(row: &Value, chat: &SourceChat) {
    let keys = object_keys(row);
    assert_eq!(
        keys,
        [
            "archived",
            "id",
            "kind",
            "last_message_at",
            "message_count",
            "name"
        ]
    );
    assert_eq!(row["id"], chat.pk);
    assert_eq!(row["name"], chat.name);
    assert_eq!(row["kind"], chat.kind);
    assert_eq!(row["message_count"], chat.messages);
    assert_eq!(row["archived"], false);
    match chat.last_unix {
        Some(ts) => assert_eq!(row["last_message_at"], format_iso(ts)),
        None => assert!(row["last_message_at"].is_null()),
    }
}

fn assert_hit(hit: &Value, message: &SourceMessage, sender_name: Option<&str>) {
    assert_eq!(object_keys(hit), ["message", "snippet"]);
    let body = &hit["message"];
    assert_eq!(body["id"], message.pk);
    assert_eq!(body["chat_id"], message.chat);
    assert_eq!(body["ts"], format_iso(unix_from_cocoa(message.cocoa)));
    assert_eq!(body["text"], message.text.as_deref().unwrap());
    assert_eq!(
        body["direction"],
        if message.from_me { "out" } else { "in" }
    );
    assert_eq!(body["kind"], kind_for(message.kind_code));
    if message.from_me {
        assert_eq!(body["sender"], "me");
    } else if let Some(jid) = message.from_jid.as_deref() {
        assert_eq!(body["sender"]["jid"], jid);
        assert_eq!(body["sender"]["name"], sender_name.unwrap());
        assert_eq!(object_keys(&body["sender"]), ["jid", "name"]);
    } else {
        assert!(body["sender"].is_object(), "incoming sender: {body}");
    }
    if message.media_path.is_none() && message.media_size.is_none() {
        assert!(body.get("media").is_none(), "unexpected media: {body}");
    }
    if message.parent.is_none() {
        assert!(body.get("reply_to").is_none(), "unexpected reply: {body}");
    }
    assert!(body.get("deleted").is_none(), "unexpected deleted: {body}");
}

fn object_keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

fn visible_chats(indexed: &Indexed, query: Option<&str>) -> Vec<SourceChat> {
    let mut chats: Vec<_> = source_chats(indexed)
        .into_iter()
        .filter(|chat| !chat.archived && query.is_none_or(|text| ascii_contains(&chat.name, text)))
        .collect();
    chats.sort_by(|left, right| match (left.last_unix, right.last_unix) {
        (Some(left_ts), Some(right_ts)) => right_ts.cmp(&left_ts).then(left.pk.cmp(&right.pk)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.pk.cmp(&right.pk),
    });
    chats
}

fn source_chats(indexed: &Indexed) -> Vec<SourceChat> {
    let conn = open_read(&indexed.database);
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZPARTNERNAME\", \"ZSESSIONTYPE\", \"ZARCHIVED\" \
             FROM \"ZWACHATSESSION\" ORDER BY \"Z_PK\"",
        )
        .expect("chats");
    let counts = message_counts(&conn);
    let lasts = last_unix_by_chat(&conn);
    let rows = stmt
        .query_map([], |row| {
            let pk: i64 = row.get(0)?;
            let session: i64 = row.get(2)?;
            let archived: Option<i64> = row.get(3)?;
            Ok(SourceChat {
                pk,
                name: row.get(1)?,
                kind: wa_mcp::source::mapping::session_kind(session)
                    .unwrap_or("other")
                    .to_string(),
                archived: archived.unwrap_or(0) != 0,
                messages: counts.get(&pk).copied().unwrap_or(0),
                last_unix: lasts.get(&pk).copied(),
            })
        })
        .expect("map chats");
    rows.collect::<Result<Vec<_>, _>>().expect("chat rows")
}

fn message_counts(conn: &Connection) -> BTreeMap<i64, i64> {
    let mut stmt = conn
        .prepare(
            "SELECT \"ZCHATSESSION\", COUNT(*) FROM \"ZWAMESSAGE\" \
             WHERE \"ZCHATSESSION\" IS NOT NULL GROUP BY \"ZCHATSESSION\"",
        )
        .expect("counts");
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("map counts");
    rows.collect::<Result<_, _>>().expect("count rows")
}

fn last_unix_by_chat(conn: &Connection) -> BTreeMap<i64, i64> {
    let mut stmt = conn
        .prepare(
            "SELECT \"ZCHATSESSION\", \"ZMESSAGEDATE\" FROM \"ZWAMESSAGE\" \
             WHERE \"ZCHATSESSION\" IS NOT NULL AND \"ZMESSAGEDATE\" IS NOT NULL",
        )
        .expect("dates");
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)))
        .expect("map dates");
    let mut lasts = BTreeMap::new();
    for (chat, cocoa) in rows.collect::<Result<Vec<_>, _>>().expect("date rows") {
        let unix = unix_from_cocoa(cocoa);
        lasts
            .entry(chat)
            .and_modify(|seen: &mut i64| *seen = (*seen).max(unix))
            .or_insert(unix);
    }
    lasts
}

fn source_message(indexed: &Indexed, text: &str) -> SourceMessage {
    let conn = open_read(&indexed.database);
    conn.query_row(
        "SELECT message.\"Z_PK\", message.\"ZCHATSESSION\", message.\"ZTEXT\", \
                message.\"ZISFROMME\", message.\"ZMESSAGEDATE\", message.\"ZFROMJID\", \
                message.\"ZMESSAGETYPE\", message.\"ZPARENTMESSAGE\", \
                media.\"ZMEDIALOCALPATH\", media.\"ZFILESIZE\" \
         FROM \"ZWAMESSAGE\" AS message \
         LEFT JOIN \"ZWAMEDIAITEM\" AS media ON media.\"Z_PK\" = message.\"ZMEDIAITEM\" \
         WHERE message.\"ZTEXT\" = ?1",
        [text],
        |row| {
            Ok(SourceMessage {
                pk: row.get(0)?,
                chat: row.get(1)?,
                text: row.get(2)?,
                from_me: row.get::<_, i64>(3)? != 0,
                cocoa: row.get(4)?,
                from_jid: row.get(5)?,
                kind_code: row.get(6)?,
                parent: row.get(7)?,
                media_path: row.get(8)?,
                media_size: row.get(9)?,
            })
        },
    )
    .unwrap_or_else(|err| panic!("message {text:?}: {err}"))
}

fn address_book_name(indexed: &Indexed, jid: &str) -> String {
    let conn = open_read(&indexed.contacts);
    conn.query_row(
        "SELECT \"ZFULLNAME\" FROM \"ZWAADDRESSBOOKCONTACT\" WHERE \"ZWHATSAPPID\" = ?1",
        [jid],
        |row| row.get(0),
    )
    .unwrap_or_else(|err| panic!("address book {jid}: {err}"))
}

fn chat_name(indexed: &Indexed, pk: i64) -> String {
    source_chats(indexed)
        .into_iter()
        .find(|chat| chat.pk == pk)
        .unwrap_or_else(|| panic!("no chat {pk}"))
        .name
}

fn kind_for(code: Option<i64>) -> &'static str {
    let Some(code) = code else {
        return wa_mcp::source::mapping::KIND_OTHER;
    };
    wa_mcp::source::mapping::MESSAGE_TYPE_CODES
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, kind)| *kind)
        .unwrap_or(wa_mcp::source::mapping::KIND_OTHER)
}

fn insert_page_chats(index: &Path) -> BTreeSet<String> {
    let conn = wa_mcp::index::open_writer(index).expect("writer");
    let mut names = BTreeSet::new();
    for n in 0..201 {
        let name = format!("Zedpage {n:04}");
        conn.execute(
            "INSERT INTO chat (id, jid, name, kind, archived, last_msg_ts, msg_count) \
             VALUES (?1, ?2, ?3, 'direct', 0, ?4, 0)",
            params![
                10_000 + n,
                format!("zed-{n}@example"),
                name,
                1_800_000_000 + n
            ],
        )
        .expect("insert chat");
        names.insert(name);
    }
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind, archived, last_msg_ts, msg_count) \
         VALUES (10201, 'zed-hidden@example', 'Zedpage hidden', 'direct', 1, 1800000000, 0)",
        [],
    )
    .expect("archived chat");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    names
}

fn insert_deleted_hit(index: &Path, text: &str) {
    let conn = wa_mcp::index::open_writer(index).expect("writer");
    conn.execute(
        "INSERT INTO message ( \
            id, chat_id, ts, sender_jid, outgoing, kind, text, deleted \
         ) VALUES (424242, 1, 1700000500, '15550002222@s.whatsapp.net', 0, 'text', ?1, 1)",
        [text],
    )
    .expect("deleted message");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
}

fn insert_page_hits(index: &Path) -> BTreeSet<String> {
    let conn = wa_mcp::index::open_writer(index).expect("writer");
    let mut texts = BTreeSet::new();
    for n in 0..101 {
        let text = format!("uniquephrase {n:04}");
        conn.execute(
            "INSERT INTO message ( \
                id, chat_id, ts, sender_jid, outgoing, kind, text, deleted \
             ) VALUES (?1, 1, ?2, NULL, 1, 'text', ?3, 0)",
            params![50_000 + n, 1_800_000_000 + n, text],
        )
        .expect("insert message");
        texts.insert(text);
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    texts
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
    assert!(ran.stderr.is_empty(), "sync stderr:\n{}", ran.stderr);
    Indexed {
        database: fixture.chat_storage,
        contacts: fixture.contacts,
        _source: source,
        home,
    }
}

impl Indexed {
    fn home(&self) -> &Path {
        self.home.path()
    }
}

fn point_source(home: &Path, database: &Path) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    fs::write(
        dir.join("config.toml"),
        format!("[source]\npath = {path}\n"),
    )
    .expect("config");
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
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.args(args);
    cmd.env("HOME", home);
    let output = cmd.output().expect("run wa-mcp");
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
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
        .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("line {line:?}: {err}")))
        .collect()
}

fn open_read(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", path.display()))
}

fn ascii_contains(name: &str, query: &str) -> bool {
    ascii_lower(name).contains(&ascii_lower(query))
}

fn ascii_lower(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            }
        })
        .collect()
}

fn unix_from_cocoa(cocoa: f64) -> i64 {
    (cocoa + COCOA_UNIX_OFFSET) as i64
}

fn format_iso(ts: i64) -> String {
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

fn format_date(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month() as u8,
        date.day()
    )
}

fn local_date(ts: i64) -> Date {
    let utc = OffsetDateTime::from_unix_timestamp(ts).expect("timestamp");
    let offset = UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC);
    utc.checked_to_offset(offset).expect("local offset").date()
}

fn toml_basic_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
