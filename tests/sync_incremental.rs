//! Incremental sync against a full rebuild of the same source.
//!
//! The oracle is [`full`](wa_mcp::index::sync::full) on a copy of the same
//! previous index. Expected rows are read back from that database. They are
//! not recomputed with the incremental helpers.

#[allow(dead_code)]
mod support;

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use proptest::prelude::*;
use rusqlite::{Connection, OpenFlags, params};
use support::fixture::{
    NewMessage, Options, build, delete_for_everyone, delete_for_me, edit_message, insert_message,
    open_writer,
};
use tempfile::TempDir;
use wa_mcp::index::rows::{Scope, ScopeMode, SyncBatch};
use wa_mcp::index::sync::{Error, Full, Incremental, full, incremental, open_incremental};
use wa_mcp::source::{decode, schema};

const COCOA_UNIX_OFFSET: i64 = 978_307_200;
const DAY: i64 = 86_400;
const WINDOW_DAYS: u32 = 14;
const SOURCE_PATH: &str = "fixture/ChatStorage.sqlite";
const PRIOR_SOURCE: &str = "fixture/previous.sqlite";

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    meta: Vec<(String, String)>,
    chats: Vec<ChatSnap>,
    people: Vec<(String, Option<String>, Option<String>, i64)>,
    messages: Vec<MessageSnap>,
}

#[derive(Debug, PartialEq, Eq)]
struct ChatSnap {
    id: i64,
    jid: String,
    name: String,
    kind: String,
    archived: i64,
    last_msg_ts: Option<i64>,
    msg_count: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct MessageSnap {
    id: i64,
    chat_id: i64,
    ts: i64,
    sender_jid: Option<String>,
    outgoing: i64,
    kind: String,
    text: Option<String>,
    media_name: Option<String>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    stanza_id: Option<String>,
    deleted: i64,
}

#[derive(Clone, Debug)]
enum Mutation {
    Insert {
        text: String,
        from_me: bool,
        age_secs: i64,
        type_code: i64,
    },
    Edit {
        slot: usize,
        text: String,
    },
    DeleteEveryone {
        slot: usize,
    },
    DeleteMe {
        slot: usize,
    },
}

#[derive(Clone, Debug)]
struct Scenario {
    now: i64,
    days: u32,
    rounds: Vec<Vec<Mutation>>,
}

#[test]
fn edit_inside_the_window_replaces_text() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    let target = max_ts_message(&writer);
    edit_message(&writer, target.pk, "ventanaeditada").expect("edit");
    let edited = decode_fixture(&fixture);
    let dir = TempDir::new().expect("incremental");
    copy_index(base.path(), dir.path());
    incremental(&incremental_job(dir.path(), &edited, now, WINDOW_DAYS)).expect("incremental");

    let row = message_by_id(dir.path(), target.pk).expect("edited row");
    assert_eq!(row.text.as_deref(), Some("ventanaeditada"));
    assert_eq!(row.deleted, 0);
    assert!(
        fts_matches(dir.path(), "ventanaeditada").contains(&target.pk),
        "fts missed the edited text"
    );
    assert!(
        !fts_matches(dir.path(), &target.text.unwrap_or_default()).contains(&target.pk),
        "fts kept the previous text"
    );
}

#[test]
fn delete_for_everyone_keeps_stored_text_and_kind() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    let prior = first_live_text(base.path());
    delete_for_everyone(&writer, prior.id).expect("delete for everyone");
    let edited = decode_fixture(&fixture);

    let inc = TempDir::new().expect("incremental");
    let rebuilt = TempDir::new().expect("full");
    copy_index(base.path(), inc.path());
    copy_index(base.path(), rebuilt.path());
    incremental(&incremental_job(inc.path(), &edited, now, WINDOW_DAYS)).expect("incremental");
    full(&full_job(rebuilt.path(), &edited, now)).expect("full");

    let row = message_by_id(inc.path(), prior.id).expect("retained row");
    assert_eq!(row.deleted, 1);
    assert_eq!(row.text, prior.text);
    assert_eq!(row.kind, prior.kind);
    assert_eq!(snapshot(inc.path()), snapshot(rebuilt.path()));
}

#[test]
fn delete_for_me_removes_the_window_row() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    let prior = first_live_text(base.path());
    let before_count = message_count(base.path());
    delete_for_me(&writer, prior.id).expect("delete for me");
    let edited = decode_fixture(&fixture);

    let inc = TempDir::new().expect("incremental");
    let rebuilt = TempDir::new().expect("full");
    copy_index(base.path(), inc.path());
    copy_index(base.path(), rebuilt.path());
    incremental(&incremental_job(inc.path(), &edited, now, WINDOW_DAYS)).expect("incremental");
    full(&full_job(rebuilt.path(), &edited, now)).expect("full");

    assert!(message_by_id(inc.path(), prior.id).is_none());
    assert_fts_integrity(inc.path());
    if let Some(token) = ascii_word(prior.text.as_deref().unwrap_or("")) {
        assert!(
            !fts_matches(inc.path(), &quote_fts(&token)).contains(&prior.id),
            "deleted text {token} still matches"
        );
    }
    assert_eq!(message_count(inc.path()), before_count - 1);
    assert_eq!(snapshot(inc.path()), snapshot(rebuilt.path()));
}

#[test]
fn new_primary_key_is_indexed_even_outside_the_window() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    let chat = direct_chat(&writer);
    let pk = insert_message(
        &writer,
        &NewMessage {
            chat_pk: chat,
            text: Some("mensaje viejo nuevo pk".to_string()),
            is_from_me: true,
            cocoa_date: cocoa(now - 400 * DAY),
            from_jid: None,
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .expect("insert");
    let edited = decode_fixture(&fixture);
    let dir = TempDir::new().expect("incremental");
    copy_index(base.path(), dir.path());
    incremental(&incremental_job(dir.path(), &edited, now, WINDOW_DAYS)).expect("incremental");

    let row = message_by_id(dir.path(), pk).expect("new pk");
    assert_eq!(row.text.as_deref(), Some("mensaje viejo nuevo pk"));
    assert_eq!(row.ts, now - 400 * DAY);
}

#[test]
fn edit_outside_the_window_stays_on_the_stored_text() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let aged = oldest_text_message(&writer);
    set_unix_date(&writer, aged.pk, aged.ts - 40 * DAY);
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");
    let stored = message_by_id(base.path(), aged.pk).expect("stored");

    edit_message(&writer, aged.pk, "no-debe-entrar").expect("edit");
    let edited = decode_fixture(&fixture);
    let inc = TempDir::new().expect("incremental");
    let rebuilt = TempDir::new().expect("full");
    copy_index(base.path(), inc.path());
    copy_index(base.path(), rebuilt.path());
    incremental(&incremental_job(inc.path(), &edited, now, WINDOW_DAYS)).expect("incremental");
    full(&full_job(rebuilt.path(), &edited, now)).expect("full");

    let row = message_by_id(inc.path(), aged.pk).expect("unchanged row");
    assert_eq!(row.text, stored.text);
    assert_eq!(row.kind, stored.kind);
    assert_eq!(row.deleted, stored.deleted);
    let rebuilt_row = message_by_id(rebuilt.path(), aged.pk).expect("full row");
    assert_eq!(rebuilt_row.text.as_deref(), Some("no-debe-entrar"));
}

#[test]
fn crash_mid_transaction_leaves_the_previous_index() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");
    let before = snapshot(base.path());

    let target = max_ts_message(&writer);
    edit_message(&writer, target.pk, "a-medias").expect("edit");
    let edited = decode_fixture(&fixture);
    let dir = TempDir::new().expect("incremental");
    copy_index(base.path(), dir.path());
    let pending = open_incremental(&incremental_job(dir.path(), &edited, now, WINDOW_DAYS))
        .expect("open transaction");

    assert!(!dir.path().join("index.db.new").exists());
    assert_eq!(snapshot(dir.path()), before);
    let busy = full(&full_job(dir.path(), &edited, now)).expect_err("second sync");
    assert!(matches!(busy, Error::Busy));

    drop(pending);

    assert_eq!(snapshot(dir.path()), before);
    assert!(!dir.path().join("index.db.new").exists());
    incremental(&incremental_job(dir.path(), &edited, now, WINDOW_DAYS)).expect("retry");
    let row = message_by_id(dir.path(), target.pk).expect("committed row");
    assert_eq!(row.text.as_deref(), Some("a-medias"));
}

#[test]
fn scope_change_restores_messages_outside_the_window() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let (chat_pk, jid) = direct_chat_jid(&writer);
    let old = text_message_on_chat(&writer, chat_pk);
    let newest = newest_source_unix(&writer);
    set_unix_date(&writer, old.pk, newest - 40 * DAY);
    install_preferences(home.path(), &fixture.preferences);
    write_config(home.path(), &fixture.chat_storage, Some(&jid));

    let first = run_sync(home.path(), &["sync"]);
    assert_eq!(first.0, 0, "{}", first.2);
    assert!(message_by_id(&app_dir(home.path()), old.pk).is_none());

    write_config(home.path(), &fixture.chat_storage, None);
    let second = run_sync(home.path(), &["sync"]);
    assert_eq!(second.0, 0, "{}", second.2);
    let row = message_by_id(&app_dir(home.path()), old.pk).expect("restored");
    assert_eq!(row.text, old.text);
}

#[test]
fn missing_scope_meta_rebuilds_an_out_of_window_edit() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let old = oldest_text_message(&writer);
    let newest = newest_source_unix(&writer);
    set_unix_date(&writer, old.pk, newest - 40 * DAY);
    install_preferences(home.path(), &fixture.preferences);
    write_config(home.path(), &fixture.chat_storage, None);

    let first = run_sync(home.path(), &["sync"]);
    assert_eq!(first.0, 0, "{}", first.2);
    edit_message(&writer, old.pk, "scope-ausente").expect("edit");
    {
        let index = index_db(home.path());
        let conn = Connection::open(&index).expect("index");
        conn.execute("DELETE FROM meta WHERE key = 'scope'", [])
            .expect("drop scope");
    }

    let second = run_sync(home.path(), &["sync"]);
    assert_eq!(second.0, 0, "{}", second.2);
    let row = message_by_id(&app_dir(home.path()), old.pk).expect("rebuilt");
    assert_eq!(row.text.as_deref(), Some("scope-ausente"));
}

#[test]
fn plain_sync_skips_out_of_window_edits_and_full_flag_applies_them() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let old = oldest_text_message(&writer);
    let newest = newest_source_unix(&writer);
    set_unix_date(&writer, old.pk, newest - 40 * DAY);
    install_preferences(home.path(), &fixture.preferences);
    write_config(home.path(), &fixture.chat_storage, None);

    let first = run_sync(home.path(), &["sync"]);
    assert_eq!(first.0, 0, "{}", first.2);
    let stored = message_by_id(&app_dir(home.path()), old.pk).expect("stored");
    edit_message(&writer, old.pk, "solo-full").expect("edit");

    let incremental = run_sync(home.path(), &["sync"]);
    assert_eq!(incremental.0, 0, "{}", incremental.2);
    let skipped = message_by_id(&app_dir(home.path()), old.pk).expect("skipped");
    assert_eq!(skipped.text, stored.text);

    let forced = run_sync(home.path(), &["sync", "--full"]);
    assert_eq!(forced.0, 0, "{}", forced.2);
    let row = message_by_id(&app_dir(home.path()), old.pk).expect("forced");
    assert_eq!(row.text.as_deref(), Some("solo-full"));
}

#[test]
fn delete_for_me_outside_the_window_stays_in_the_index() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let aged = oldest_text_message(&writer);
    set_unix_date(&writer, aged.pk, aged.ts - 40 * DAY);
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");
    let stored = message_by_id(base.path(), aged.pk).expect("stored");

    delete_for_me(&writer, aged.pk).expect("delete for me");
    let edited = decode_fixture(&fixture);
    let inc = TempDir::new().expect("incremental");
    let rebuilt = TempDir::new().expect("full");
    copy_index(base.path(), inc.path());
    copy_index(base.path(), rebuilt.path());
    incremental(&incremental_job(inc.path(), &edited, now, WINDOW_DAYS)).expect("incremental");
    full(&full_job(rebuilt.path(), &edited, now)).expect("full");

    let mut inc_snap = snapshot(inc.path());
    let full_snap = snapshot(rebuilt.path());
    assert_eq!(inc_snap.meta, full_snap.meta);
    assert_eq!(inc_snap.people, full_snap.people);
    assert_fts_integrity(inc.path());
    assert_fts_integrity(rebuilt.path());

    let kept_at = inc_snap
        .messages
        .iter()
        .position(|row| row.id == aged.pk)
        .expect("kept");
    let kept = inc_snap.messages.remove(kept_at);
    assert_eq!(kept.text, stored.text);
    assert_eq!(kept.kind, stored.kind);
    assert!(full_snap.messages.iter().all(|row| row.id != aged.pk));
    assert_eq!(inc_snap.messages, full_snap.messages);

    let inc_chat = inc_snap
        .chats
        .iter_mut()
        .find(|chat| chat.id == kept.chat_id)
        .expect("chat");
    let full_chat = full_snap
        .chats
        .iter()
        .find(|chat| chat.id == kept.chat_id)
        .expect("full chat");
    assert_eq!(inc_chat.msg_count, full_chat.msg_count + 1);
    inc_chat.msg_count = full_chat.msg_count;
    assert_eq!(inc_snap.chats, full_snap.chats);
}

#[test]
fn incremental_writes_last_sync_source_path_and_scope() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    let mut baseline = full_job(base.path(), &batch, now);
    baseline.source_path = Some(PRIOR_SOURCE);
    full(&baseline).expect("baseline");
    assert_eq!(
        meta_get(&snapshot(base.path()).meta, "source_path").as_deref(),
        Some(PRIOR_SOURCE)
    );
    let (inc, rebuilt) = pair_sync(base.path(), &batch, now + DAY);

    let meta = snapshot(inc.path()).meta;
    let expected_sync = (now + DAY).to_string();
    assert_eq!(
        meta_get(&meta, "last_sync_unix").as_deref(),
        Some(expected_sync.as_str())
    );
    assert_eq!(meta_get(&meta, "source_path").as_deref(), Some(SOURCE_PATH));
    let scope = meta_get(&meta, "scope").expect("scope");
    assert_eq!(
        scope,
        meta_get(&snapshot(rebuilt.path()).meta, "scope").expect("full scope")
    );
    assert!(scope.contains("\"all\""));
}

#[test]
fn chat_name_kind_and_archived_are_refreshed() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    let group = session_pk(&writer, 1);
    let changed = writer
        .execute(
            "UPDATE \"ZWACHATSESSION\" \
             SET \"ZPARTNERNAME\" = 'Familia Norte', \"ZARCHIVED\" = 1, \"ZSESSIONTYPE\" = 2 \
             WHERE \"Z_PK\" = ?1",
            params![group],
        )
        .expect("update chat");
    assert_eq!(changed, 1);
    let edited = decode_fixture(&fixture);
    let (inc, _) = pair_sync(base.path(), &edited, now);
    let chat = chat_by_id(inc.path(), group).expect("chat");
    assert_eq!(chat.name, "Familia Norte");
    assert_eq!(chat.kind, "broadcast");
    assert_eq!(chat.archived, 1);
}

#[test]
fn new_chat_is_indexed() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    writer
        .execute(
            "INSERT INTO \"ZWACHATSESSION\" \
             (\"Z_PK\", \"ZCONTACTJID\", \"ZSESSIONTYPE\", \"ZPARTNERNAME\", \"ZARCHIVED\") \
             VALUES (100, '19990001111@s.whatsapp.net', 0, 'Nueva Charla', 0)",
            [],
        )
        .expect("insert chat");
    let pk = insert_message(
        &writer,
        &NewMessage {
            chat_pk: 100,
            text: Some("hola nueva".to_string()),
            is_from_me: true,
            cocoa_date: cocoa(now),
            from_jid: None,
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .expect("insert message");
    let edited = decode_fixture(&fixture);
    let (inc, _) = pair_sync(base.path(), &edited, now);
    let chat = chat_by_id(inc.path(), 100).expect("new chat");
    assert_eq!(chat.name, "Nueva Charla");
    assert_eq!(chat.kind, "direct");
    let row = message_by_id(inc.path(), pk).expect("new message");
    assert_eq!(row.text.as_deref(), Some("hola nueva"));
    assert_eq!(row.chat_id, 100);
}

#[test]
fn hard_deleted_chat_disappears() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");
    let broadcast = session_pk(&writer, 2);
    assert!(chat_by_id(base.path(), broadcast).is_some());

    writer
        .execute(
            "DELETE FROM \"ZWAMESSAGE\" WHERE \"ZCHATSESSION\" = ?1",
            params![broadcast],
        )
        .expect("delete messages");
    let removed = writer
        .execute(
            "DELETE FROM \"ZWACHATSESSION\" WHERE \"Z_PK\" = ?1",
            params![broadcast],
        )
        .expect("delete chat");
    assert_eq!(removed, 1);
    let edited = decode_fixture(&fixture);
    let (inc, _) = pair_sync(base.path(), &edited, now);
    assert!(chat_by_id(inc.path(), broadcast).is_none());
    assert!(
        snapshot(inc.path())
            .messages
            .iter()
            .all(|row| row.chat_id != broadcast)
    );
}

#[test]
fn contact_rename_refreshes_the_person_and_direct_chat() {
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let _writer = open_writer(&fixture).expect("writer");
    let batch = decode_fixture(&fixture);
    let now = newest_ts(&batch);
    let base = TempDir::new().expect("base");
    full(&full_job(base.path(), &batch, now)).expect("baseline");

    {
        let contacts = Connection::open(&fixture.contacts).expect("contacts");
        let changed = contacts
            .execute(
                "UPDATE \"ZWAADDRESSBOOKCONTACT\" SET \"ZFULLNAME\" = ?1",
                params!["Ana Actualizada"],
            )
            .expect("rename");
        assert_eq!(changed, 1);
    }
    let edited = decode_fixture(&fixture);
    let (inc, _) = pair_sync(base.path(), &edited, now);
    let jid = "15550002222@s.whatsapp.net";
    let chat = snapshot(inc.path())
        .chats
        .into_iter()
        .find(|chat| chat.jid == jid)
        .expect("direct chat");
    assert_eq!(chat.name, "Ana Actualizada");
    let person = snapshot(inc.path())
        .people
        .into_iter()
        .find(|person| person.0 == jid)
        .expect("person");
    assert_eq!(person.1.as_deref(), Some("Ana Actualizada"));
}

#[test]
fn source_high_water_below_the_index_rebuilds() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("root");
    let fixture = build(root.path(), &default_options()).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let aged = oldest_text_message(&writer);
    let newest = newest_source_unix(&writer);
    set_unix_date(&writer, aged.pk, newest - 40 * DAY);
    let top = max_source_pk(&writer);
    assert_ne!(top, aged.pk);
    install_preferences(home.path(), &fixture.preferences);
    write_config(home.path(), &fixture.chat_storage, None);

    let first = run_sync(home.path(), &["sync"]);
    assert_eq!(first.0, 0, "{}", first.2);
    assert!(message_by_id(&app_dir(home.path()), aged.pk).is_some());

    delete_for_me(&writer, aged.pk).expect("delete aged");
    delete_for_me(&writer, top).expect("delete high water");
    let second = run_sync(home.path(), &["sync"]);
    assert_eq!(second.0, 0, "{}", second.2);
    assert!(
        message_by_id(&app_dir(home.path()), aged.pk).is_none(),
        "out-of-window row survived a regressed high-water"
    );
}

#[test]
fn locked_index_does_not_snapshot_a_bad_source() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("root");
    let database = root.path().join("ChatStorage.sqlite");
    fs::write(&database, b"not a database").expect("corrupt source");
    write_config(home.path(), &database, None);
    let app = app_dir(home.path());
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.join("index.lock"))
        .expect("lock file");
    lock_file.try_lock().expect("hold index.lock");

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.0, 1, "stdout:\n{}\nstderr:\n{}", ran.1, ran.2);
    assert!(
        ran.2.contains("another sync is running"),
        "stderr:\n{}",
        ran.2
    );
    assert_eq!(snapshot_names(&app), Vec::<String>::new());
    drop(lock_file);
}

fn proptest_seed() -> u64 {
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEED: OnceLock<u64> = OnceLock::new();
    *SEED.get_or_init(|| match std::env::var("WA_PROPTEST_SEED") {
        Ok(raw) => raw
            .parse()
            .unwrap_or_else(|_| panic!("WA_PROPTEST_SEED must be a u64, got {raw}")),
        Err(_) => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos() as u64,
    })
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        cases: 96,
        rng_seed: proptest::test_runner::RngSeed::Fixed(proptest_seed()),
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn incremental_matches_full_over_fixture_mutations(scenario in scenario_strategy()) {
        let seed = proptest_seed();
        let root = TempDir::new().expect("root");
        let fixture = build(root.path(), &default_options()).expect("fixture");
        let writer = open_writer(&fixture).expect("writer");
        let initial = decode_fixture(&fixture);
        let previous = TempDir::new().expect("previous");
        full(&full_job(previous.path(), &initial, scenario.now)).expect("baseline");

        let mut now = scenario.now;
        let mut clock = max_source_pk(&writer);
        let mut inserted = BTreeSet::new();
        let mut fresh_tokens = BTreeSet::new();
        let mut stale: Vec<(i64, String)> = Vec::new();
        let chat = direct_chat(&writer);
        for mutations in &scenario.rounds {
            for mutation in mutations {
                let newest = current_newest(&writer, now);
                let covered = covered_start(now, newest, scenario.days);
                apply_mutation(
                    &writer,
                    mutation,
                    chat,
                    newest,
                    covered,
                    &mut Mutate {
                        inserted: &mut inserted,
                        clock: &mut clock,
                        fresh_tokens: &mut fresh_tokens,
                        stale: &mut stale,
                    },
                );
            }
            let edited = decode_fixture(&fixture);
            let inc = TempDir::new().expect("incremental");
            let rebuilt = TempDir::new().expect("full");
            copy_index(previous.path(), inc.path());
            copy_index(previous.path(), rebuilt.path());
            incremental(&incremental_job(inc.path(), &edited, now, scenario.days))
                .expect("incremental");
            full(&full_job(rebuilt.path(), &edited, now)).expect("full");
            prop_assert_eq!(
                snapshot(inc.path()),
                snapshot(rebuilt.path()),
                "WA_PROPTEST_SEED={}",
                seed
            );
            let inc_fts = fts_error(inc.path());
            let full_fts = fts_error(rebuilt.path());
            prop_assert!(
                inc_fts.is_ok(),
                "incremental fts integrity: {inc_fts:?}; WA_PROPTEST_SEED={seed}"
            );
            prop_assert!(
                full_fts.is_ok(),
                "full fts integrity: {full_fts:?}; WA_PROPTEST_SEED={seed}"
            );
            let mut tokens: Vec<String> = fresh_tokens.iter().cloned().collect();
            tokens.sort();
            tokens.truncate(8);
            prop_assert_eq!(
                match_hits(inc.path(), &tokens),
                match_hits(rebuilt.path(), &tokens),
                "WA_PROPTEST_SEED={}",
                seed
            );
            for (id, token) in &stale {
                let kept = message_by_id(inc.path(), *id)
                    .and_then(|row| row.text)
                    .is_some_and(|text| ascii_words(&text).iter().any(|word| word == token));
                if !kept {
                    prop_assert!(
                        !fts_matches(inc.path(), &quote_fts(token)).contains(id),
                        "old token {token} still matches {id}; WA_PROPTEST_SEED={seed}"
                    );
                }
            }
            copy_index(inc.path(), previous.path());
            inserted.clear();
            now = now.saturating_add(DAY);
        }
    }
}

fn scenario_strategy() -> impl Strategy<Value = Scenario> {
    (
        1_500_000_000i64..2_000_000_000,
        0u32..45,
        proptest::collection::vec(proptest::collection::vec(mutation_strategy(), 0..8), 2..5),
    )
        .prop_map(|(now, days, rounds)| Scenario { now, days, rounds })
}

fn mutation_strategy() -> impl Strategy<Value = Mutation> {
    let text = prop_oneof![
        4 => "[ -~]{0,36}",
        1 => Just(String::new()),
        1 => Just("café".to_string()),
        1 => Just("a\"b".to_string()),
        1 => "[a-z]{40,72}",
    ];
    prop_oneof![
        4 => (text.clone(), any::<bool>(), 0i64..4_000_000, -8i64..40).prop_map(
            |(text, from_me, age_secs, type_code)| Mutation::Insert {
                text,
                from_me,
                age_secs,
                type_code,
            }
        ),
        3 => (0usize..20_000, text).prop_map(|(slot, text)| Mutation::Edit { slot, text }),
        2 => (0usize..20_000).prop_map(|slot| Mutation::DeleteEveryone { slot }),
        2 => (0usize..20_000).prop_map(|slot| Mutation::DeleteMe { slot }),
    ]
}

struct Mutate<'a> {
    inserted: &'a mut BTreeSet<i64>,
    clock: &'a mut i64,
    fresh_tokens: &'a mut BTreeSet<String>,
    stale: &'a mut Vec<(i64, String)>,
}

fn apply_mutation(
    writer: &Connection,
    mutation: &Mutation,
    chat: i64,
    newest: i64,
    covered: i64,
    state: &mut Mutate<'_>,
) {
    match mutation {
        Mutation::Insert {
            text,
            from_me,
            age_secs,
            type_code,
        } => {
            state.fresh_tokens.extend(ascii_words(text));
            *state.clock += 1;
            let pk = *state.clock;
            insert_with_pk(
                writer,
                pk,
                &NewMessage {
                    chat_pk: chat,
                    text: Some(text.clone()),
                    is_from_me: *from_me,
                    cocoa_date: cocoa(newest - *age_secs),
                    from_jid: (!from_me).then(|| "15550002222@s.whatsapp.net".to_string()),
                    group_member: None,
                    message_type: Some(*type_code),
                    stanza_id: None,
                    push_name: None,
                    media_item: None,
                    parent_message: None,
                },
            );
            state.inserted.insert(pk);
        }
        Mutation::Edit { slot, text } => {
            let Some(pk) = pick_target(writer, *slot, covered, state.inserted) else {
                return;
            };
            if let Some(old) = source_text(writer, pk) {
                let next = ascii_words(text);
                if let Some(token) = ascii_words(&old)
                    .into_iter()
                    .find(|word| !next.contains(word))
                {
                    state.stale.push((pk, token));
                }
            }
            state.fresh_tokens.extend(ascii_words(text));
            edit_message(writer, pk, text).expect("edit");
        }
        Mutation::DeleteEveryone { slot } => {
            let Some(pk) = pick_target(writer, *slot, covered, state.inserted) else {
                return;
            };
            delete_for_everyone(writer, pk).expect("delete for everyone");
        }
        Mutation::DeleteMe { slot } => {
            let Some(pk) = pick_target(writer, *slot, covered, state.inserted) else {
                return;
            };
            delete_for_me(writer, pk).expect("delete for me");
            state.inserted.remove(&pk);
        }
    }
}

fn insert_with_pk(conn: &Connection, pk: i64, message: &NewMessage) {
    conn.execute(
        "INSERT INTO \"ZWAMESSAGE\" ( \
            \"Z_PK\", \"ZCHATSESSION\", \"ZTEXT\", \"ZISFROMME\", \"ZMESSAGEDATE\", \
            \"ZFROMJID\", \"ZGROUPMEMBER\", \"ZMESSAGETYPE\", \"ZSTANZAID\", \
            \"ZPUSHNAME\", \"ZMEDIAITEM\", \"ZPARENTMESSAGE\" \
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            pk,
            message.chat_pk,
            message.text,
            i64::from(message.is_from_me),
            message.cocoa_date,
            message.from_jid,
            message.group_member,
            message.message_type,
            message.stanza_id,
            message.push_name,
            message.media_item,
            message.parent_message,
        ],
    )
    .expect("insert explicit pk");
}

/// Messages at or after this instant are inside both a wall-clock window
/// ending at `now` and a window ending at the newest source message.
fn covered_start(now: i64, newest: i64, days: u32) -> i64 {
    now.min(newest)
        .saturating_sub(i64::from(days).saturating_mul(DAY))
}

fn pick_target(
    writer: &Connection,
    slot: usize,
    covered: i64,
    inserted: &BTreeSet<i64>,
) -> Option<i64> {
    let mut ids = Vec::new();
    for (pk, ts) in source_pk_times(writer) {
        if ts >= covered || inserted.contains(&pk) {
            ids.push(pk);
        }
    }
    ids.sort();
    if ids.is_empty() {
        None
    } else {
        Some(ids[slot % ids.len()])
    }
}

fn default_options() -> Options {
    Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    }
}

fn all_scope() -> Scope {
    Scope {
        mode: ScopeMode::All,
        exclude_chats: Vec::new(),
        exclude_contacts: Vec::new(),
        allow_chats: Vec::new(),
    }
}

fn full_job<'a>(dir: &'a Path, batch: &'a SyncBatch, now: i64) -> Full<'a> {
    Full {
        dir,
        batch,
        scope: all_scope_static(),
        source_path: Some(SOURCE_PATH),
        now_unix: now,
    }
}

fn incremental_job<'a>(
    dir: &'a Path,
    batch: &'a SyncBatch,
    now: i64,
    days: u32,
) -> Incremental<'a> {
    Incremental {
        dir,
        batch,
        scope: all_scope_static(),
        source_path: Some(SOURCE_PATH),
        now_unix: now,
        reply_window_days: days,
    }
}

fn all_scope_static() -> &'static Scope {
    use std::sync::OnceLock;
    static SCOPE: OnceLock<Scope> = OnceLock::new();
    SCOPE.get_or_init(all_scope)
}

fn decode_fixture(fixture: &support::fixture::Fixture) -> SyncBatch {
    let conn = Connection::open_with_flags(&fixture.chat_storage, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open fixture");
    let absent = schema::check(&conn).expect("schema");
    decode::decode(
        &conn,
        &absent,
        Some(fixture.contacts.as_path()),
        Some("15550001111@s.whatsapp.net"),
    )
    .expect("decode")
}

fn copy_index(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("dest");
    fs::copy(from.join("index.db"), to.join("index.db")).expect("copy index");
}

fn pair_sync(base: &Path, batch: &SyncBatch, now: i64) -> (TempDir, TempDir) {
    let inc = TempDir::new().expect("incremental");
    let rebuilt = TempDir::new().expect("full");
    copy_index(base, inc.path());
    copy_index(base, rebuilt.path());
    incremental(&incremental_job(inc.path(), batch, now, WINDOW_DAYS)).expect("incremental");
    full(&full_job(rebuilt.path(), batch, now)).expect("full");
    assert_eq!(snapshot(inc.path()), snapshot(rebuilt.path()));
    (inc, rebuilt)
}

fn meta_get(meta: &[(String, String)], key: &str) -> Option<String> {
    meta.iter()
        .find(|(stored, _)| stored == key)
        .map(|(_, value)| value.clone())
}

fn session_pk(conn: &Connection, session_type: i64) -> i64 {
    conn.query_row(
        "SELECT \"Z_PK\" FROM \"ZWACHATSESSION\" WHERE \"ZSESSIONTYPE\" = ?1 ORDER BY \"Z_PK\" LIMIT 1",
        params![session_type],
        |row| row.get(0),
    )
    .expect("session")
}

fn chat_by_id(dir: &Path, id: i64) -> Option<ChatSnap> {
    snapshot(dir).chats.into_iter().find(|chat| chat.id == id)
}

fn max_source_pk(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT COALESCE(MAX(\"Z_PK\"), 0) FROM \"ZWAMESSAGE\"",
        [],
        |row| row.get(0),
    )
    .expect("max pk")
}

fn current_newest(conn: &Connection, fallback: i64) -> i64 {
    source_pk_times(conn)
        .into_iter()
        .map(|(_, ts)| ts)
        .max()
        .unwrap_or(fallback)
}

fn source_text(conn: &Connection, pk: i64) -> Option<String> {
    conn.query_row(
        "SELECT \"ZTEXT\" FROM \"ZWAMESSAGE\" WHERE \"Z_PK\" = ?1",
        params![pk],
        |row| row.get(0),
    )
    .ok()
    .flatten()
}

fn match_hits(dir: &Path, tokens: &[String]) -> Vec<(String, Vec<i64>)> {
    tokens
        .iter()
        .map(|token| (token.clone(), fts_matches(dir, &quote_fts(token))))
        .collect()
}

fn snapshot_names(app: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(app).expect("app dir") {
        let entry = entry.expect("entry");
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("snapshot-") {
            names.push(name.into_owned());
        }
    }
    names.sort();
    names
}

fn newest_ts(batch: &SyncBatch) -> i64 {
    batch
        .messages
        .iter()
        .map(|message| message.ts)
        .max()
        .expect("messages")
}

fn cocoa(unix: i64) -> f64 {
    (unix - COCOA_UNIX_OFFSET) as f64
}

fn unix_from_cocoa(cocoa: f64) -> i64 {
    let sum = cocoa + COCOA_UNIX_OFFSET as f64;
    if sum >= 0.0 {
        sum.floor() as i64
    } else {
        sum.ceil() as i64
    }
}

struct SourceText {
    pk: i64,
    ts: i64,
    text: Option<String>,
}

fn source_pk_times(conn: &Connection) -> Vec<(i64, i64)> {
    let mut stmt = conn
        .prepare("SELECT \"Z_PK\", \"ZMESSAGEDATE\" FROM \"ZWAMESSAGE\" ORDER BY \"Z_PK\"")
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?)))
        .expect("query");
    rows.map(|row| {
        let (pk, cocoa) = row.expect("row");
        (pk, unix_from_cocoa(cocoa))
    })
    .collect()
}

fn newest_source_unix(conn: &Connection) -> i64 {
    source_pk_times(conn)
        .into_iter()
        .map(|(_, ts)| ts)
        .max()
        .expect("source messages")
}

fn max_ts_message(conn: &Connection) -> SourceText {
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZMESSAGEDATE\", \"ZTEXT\" FROM \"ZWAMESSAGE\" \
             ORDER BY \"ZMESSAGEDATE\" DESC, \"Z_PK\" DESC LIMIT 1",
        )
        .expect("prepare");
    stmt.query_row([], |row| {
        Ok(SourceText {
            pk: row.get(0)?,
            ts: unix_from_cocoa(row.get(1)?),
            text: row.get(2)?,
        })
    })
    .expect("newest message")
}

fn oldest_text_message(conn: &Connection) -> SourceText {
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZMESSAGEDATE\", \"ZTEXT\" FROM \"ZWAMESSAGE\" \
             WHERE \"ZTEXT\" IS NOT NULL \
             ORDER BY \"ZMESSAGEDATE\", \"Z_PK\" LIMIT 1",
        )
        .expect("prepare");
    stmt.query_row([], |row| {
        Ok(SourceText {
            pk: row.get(0)?,
            ts: unix_from_cocoa(row.get(1)?),
            text: row.get(2)?,
        })
    })
    .expect("oldest text")
}

fn text_message_on_chat(conn: &Connection, chat: i64) -> SourceText {
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZMESSAGEDATE\", \"ZTEXT\" FROM \"ZWAMESSAGE\" \
             WHERE \"ZCHATSESSION\" = ?1 AND \"ZTEXT\" IS NOT NULL \
             ORDER BY \"Z_PK\" LIMIT 1",
        )
        .expect("prepare");
    stmt.query_row(params![chat], |row| {
        Ok(SourceText {
            pk: row.get(0)?,
            ts: unix_from_cocoa(row.get(1)?),
            text: row.get(2)?,
        })
    })
    .expect("chat text")
}

fn set_unix_date(conn: &Connection, pk: i64, unix: i64) {
    let changed = conn
        .execute(
            "UPDATE \"ZWAMESSAGE\" SET \"ZMESSAGEDATE\" = ?1 WHERE \"Z_PK\" = ?2",
            params![cocoa(unix), pk],
        )
        .expect("shift date");
    assert_eq!(changed, 1);
}

fn direct_chat(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT \"Z_PK\" FROM \"ZWACHATSESSION\" WHERE \"ZSESSIONTYPE\" = 0 ORDER BY \"Z_PK\" LIMIT 1",
        [],
        |row| row.get(0),
    )
    .expect("direct chat")
}

fn direct_chat_jid(conn: &Connection) -> (i64, String) {
    conn.query_row(
        "SELECT \"Z_PK\", \"ZCONTACTJID\" FROM \"ZWACHATSESSION\" \
         WHERE \"ZSESSIONTYPE\" = 0 ORDER BY \"Z_PK\" LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .expect("direct chat jid")
}

fn snapshot(dir: &Path) -> Snapshot {
    let conn = Connection::open_with_flags(dir.join("index.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open index");
    Snapshot {
        meta: meta_rows(&conn),
        chats: chat_rows(&conn),
        people: person_rows(&conn),
        messages: message_rows(&conn),
    }
}

fn meta_rows(conn: &Connection) -> Vec<(String, String)> {
    let mut stmt = conn
        .prepare("SELECT key, value FROM meta ORDER BY key")
        .expect("meta");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("meta rows")
        .map(|row| row.expect("meta row"))
        .collect()
}

fn chat_rows(conn: &Connection) -> Vec<ChatSnap> {
    let mut stmt = conn
        .prepare(
            "SELECT id, jid, name, kind, archived, last_msg_ts, msg_count \
             FROM chat ORDER BY id",
        )
        .expect("chats");
    stmt.query_map([], |row| {
        Ok(ChatSnap {
            id: row.get(0)?,
            jid: row.get(1)?,
            name: row.get(2)?,
            kind: row.get(3)?,
            archived: row.get(4)?,
            last_msg_ts: row.get(5)?,
            msg_count: row.get(6)?,
        })
    })
    .expect("chat rows")
    .map(|row| row.expect("chat row"))
    .collect()
}

fn person_rows(conn: &Connection) -> Vec<(String, Option<String>, Option<String>, i64)> {
    let mut stmt = conn
        .prepare("SELECT jid, name, phone, is_me FROM person ORDER BY jid")
        .expect("people");
    stmt.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .expect("person rows")
    .map(|row| row.expect("person row"))
    .collect()
}

fn message_rows(conn: &Connection) -> Vec<MessageSnap> {
    let mut stmt = conn
        .prepare(
            "SELECT id, chat_id, ts, sender_jid, outgoing, kind, text, \
                    media_name, media_size, reply_to, stanza_id, deleted \
             FROM message ORDER BY id",
        )
        .expect("messages");
    stmt.query_map([], |row| {
        Ok(MessageSnap {
            id: row.get(0)?,
            chat_id: row.get(1)?,
            ts: row.get(2)?,
            sender_jid: row.get(3)?,
            outgoing: row.get(4)?,
            kind: row.get(5)?,
            text: row.get(6)?,
            media_name: row.get(7)?,
            media_size: row.get(8)?,
            reply_to: row.get(9)?,
            stanza_id: row.get(10)?,
            deleted: row.get(11)?,
        })
    })
    .expect("message rows")
    .map(|row| row.expect("message row"))
    .collect()
}

fn assert_fts_integrity(dir: &Path) {
    fts_error(dir).expect("fts integrity-check");
}

fn fts_error(dir: &Path) -> Result<(), rusqlite::Error> {
    let conn = Connection::open(dir.join("index.db"))?;
    conn.execute(
        "INSERT INTO message_fts(message_fts, rank) VALUES('integrity-check', 1)",
        [],
    )?;
    Ok(())
}

fn quote_fts(token: &str) -> String {
    format!("\"{}\"", token.replace('"', "\"\""))
}

fn ascii_word(text: &str) -> Option<String> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .find(|word| word.len() >= 3)
        .map(str::to_string)
}

fn ascii_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = text
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| word.len() >= 3)
        .map(str::to_string)
        .collect();
    words.sort();
    words.dedup();
    words
}

fn fts_matches(dir: &Path, term: &str) -> Vec<i64> {
    let conn = Connection::open_with_flags(dir.join("index.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open index");
    let mut stmt = conn
        .prepare("SELECT rowid FROM message_fts WHERE message_fts MATCH ?1 ORDER BY rowid")
        .expect("match");
    stmt.query_map(params![term], |row| row.get(0))
        .expect("match rows")
        .map(|row| row.expect("match row"))
        .collect()
}

fn message_by_id(dir: &Path, id: i64) -> Option<MessageSnap> {
    snapshot(dir).messages.into_iter().find(|row| row.id == id)
}

fn first_live_text(dir: &Path) -> MessageSnap {
    snapshot(dir)
        .messages
        .into_iter()
        .find(|row| row.deleted == 0 && row.text.as_deref().is_some_and(|text| !text.is_empty()))
        .expect("live text")
}

fn message_count(dir: &Path) -> i64 {
    let conn = Connection::open_with_flags(dir.join("index.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open index");
    conn.query_row("SELECT COUNT(*) FROM message", [], |row| row.get(0))
        .expect("count")
}

fn app_dir(home: &Path) -> PathBuf {
    wa_mcp::cli::paths::app_dir_in(home)
}

fn index_db(home: &Path) -> PathBuf {
    app_dir(home).join("index.db")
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

fn write_config(home: &Path, database: &Path, exclude_jid: Option<&str>) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let mut text = format!(
        "[source]\npath = {}\n\n[index]\nreply_window_days = {WINDOW_DAYS}\n",
        toml_basic(&database.display().to_string())
    );
    if let Some(jid) = exclude_jid {
        text.push_str(&format!(
            "\n[scope]\nexclude_chats = [{}]\n",
            toml_basic(jid)
        ));
    }
    fs::write(dir.join("config.toml"), text).expect("config");
}

fn toml_basic(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn run_sync(home: &Path, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp");
    cmd.args(args);
    cmd.env("HOME", home);
    let asserted = cmd.assert();
    let output: &Output = asserted.get_output();
    (
        output.status.code().expect("exit"),
        String::from_utf8(output.stdout.clone()).expect("stdout"),
        String::from_utf8(output.stderr.clone()).expect("stderr"),
    )
}
