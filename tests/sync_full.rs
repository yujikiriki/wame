//! Full rebuild: scope, names, carry-over, and publish-by-rename.
//!
//! Expected names and membership below are literals. They are not computed
//! by the same chain the index uses.

use std::path::Path;

use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::open_read_only;
use wa_mcp::index::rows::{Scope, ScopeMode, SourceChat, SourceMessage, SourcePerson, SyncBatch};
use wa_mcp::index::sync::{Full, full, stage};

const NOW: i64 = 1_700_000_000;
const SOURCE: &str = "snap/ChatStorage.sqlite";

const OWN: &str = "15550001111@s.whatsapp.net";
const ADA: &str = "15550002222@s.whatsapp.net";
const BEA: &str = "15550003333@s.whatsapp.net";
const PACO: &str = "15550004444@s.whatsapp.net";
const PHONE: &str = "15550005555@s.whatsapp.net";
const LUZ: &str = "15550006666@s.whatsapp.net";
const BOB: &str = "15550007777@s.whatsapp.net";
const ZOE: &str = "15550008888@s.whatsapp.net";
const CARMEN: &str = "15550009999@s.whatsapp.net";
const CARA: &str = "15550001010@s.whatsapp.net";
const LID: &str = "abc@lid";
const GROUP: &str = "120363000000000001@g.us";
const FAMILY: &str = "120363000000000002@g.us";
const BROADCAST: &str = "15550001212@broadcast";

#[test]
fn in_scope_rows_are_indexed() {
    let dir = temp_dir();
    let mut bea = chat(2, BEA, "direct", Some("Bea"));
    bea.archived = true;
    let mut ada_in = text_message(1, 1, 10, "hola ada");
    ada_in.sender_jid = Some(ADA.to_string());
    let mut reply = text_message(2, 1, 30, "reply");
    reply.outgoing = true;
    reply.sender_jid = Some(OWN.to_string());
    reply.media_name = Some("pic.jpg".to_string());
    reply.media_size = Some(12);
    reply.reply_to_pk = Some(1);
    reply.stanza_id = Some("stanza-1".to_string());
    let mut paco = text_message(3, 5, 20, "en el grupo");
    paco.sender_jid = Some(PACO.to_string());
    let mut lid = text_message(5, 5, 25, "lid hello");
    lid.sender_jid = Some(LID.to_string());
    let orphan = text_message(99, 404, 1, "orphanbody");

    let mut batch = batch(
        vec![
            chat(1, ADA, "direct", Some("Ada")),
            bea,
            chat(3, PHONE, "direct", None),
            chat(4, LUZ, "direct", Some("Luz")),
            chat(5, GROUP, "group", Some("José")),
            chat(6, BROADCAST, "broadcast", None),
        ],
        vec![
            person(ADA, Some("Ada Lovelace"), Some("A")),
            person(BEA, None, Some("Bee")),
            person(PACO, None, Some("Paco")),
            person(LUZ, Some(""), Some("should-not-win")),
            person(LID, None, Some("Lid")),
        ],
        vec![ada_in, reply, paco, lid, orphan],
    );
    batch.own_jid = Some(OWN.to_string());
    batch.source_pks_in_window = vec![100, 2];
    batch.warnings = vec![
        "unknown message type code 42 (1)".to_string(),
        "say \"hi\"".to_string(),
    ];

    full(&job(dir.path(), &batch, &all_scope())).expect("full sync");

    let db = dir.path().join("index.db");
    let chats = chats_in(&db);
    assert_eq!(chats.len(), 6);
    expect_chat(
        &chats,
        chat_row(1, ADA, "Ada Lovelace", "direct", 0, Some(30), 2),
    );
    expect_chat(&chats, chat_row(2, BEA, "Bea", "direct", 1, None, 0));
    expect_chat(
        &chats,
        chat_row(3, PHONE, "15550005555", "direct", 0, None, 0),
    );
    expect_chat(&chats, chat_row(4, LUZ, "Luz", "direct", 0, None, 0));
    expect_chat(&chats, chat_row(5, GROUP, "José", "group", 0, Some(25), 2));
    expect_chat(
        &chats,
        chat_row(6, BROADCAST, BROADCAST, "broadcast", 0, None, 0),
    );

    let people = people_in(&db);
    expect_person(&people, ADA, Some("Ada Lovelace"), Some("15550002222"), 0);
    expect_person(&people, BEA, Some("Bea"), Some("15550003333"), 0);
    expect_person(&people, PACO, Some("Paco"), Some("15550004444"), 0);
    expect_person(&people, PHONE, Some("15550005555"), Some("15550005555"), 0);
    expect_person(&people, LUZ, Some("Luz"), Some("15550006666"), 0);
    expect_person(&people, LID, Some("Lid"), None, 0);
    expect_person(&people, OWN, Some("15550001111"), Some("15550001111"), 1);
    assert_eq!(people.len(), 7);

    let messages = messages_in(&db);
    assert_eq!(messages.len(), 4);
    let ada = message(&messages, 1);
    assert_eq!(ada.chat_id, 1);
    assert_eq!(ada.ts, 10);
    assert_eq!(ada.sender_jid.as_deref(), Some(ADA));
    assert_eq!(ada.outgoing, 0);
    assert_eq!(ada.kind, "text");
    assert_eq!(ada.text.as_deref(), Some("hola ada"));
    assert_eq!(ada.deleted, 0);

    let sent = message(&messages, 2);
    assert_eq!(sent.sender_jid, None);
    assert_eq!(sent.outgoing, 1);
    assert_eq!(sent.text.as_deref(), Some("reply"));
    assert_eq!(sent.media_name.as_deref(), Some("pic.jpg"));
    assert_eq!(sent.media_size, Some(12));
    assert_eq!(sent.reply_to, Some(1));
    assert_eq!(sent.stanza_id.as_deref(), Some("stanza-1"));
    assert_eq!(sent.deleted, 0);

    assert!(messages.iter().all(|row| row.id != 99));
    assert!(
        messages
            .iter()
            .all(|row| row.text.as_deref() != Some("orphanbody"))
    );
    assert_eq!(fts_ids(&db, "hola"), vec![1]);
    assert_eq!(fts_ids(&db, "orphanbody"), Vec::<i64>::new());

    assert_eq!(meta(&db, "schema_version").as_deref(), Some("1"));
    assert_eq!(meta(&db, "last_sync_unix").as_deref(), Some("1700000000"));
    assert_eq!(meta(&db, "high_water_pk").as_deref(), Some("100"));
    assert_eq!(meta(&db, "source_path").as_deref(), Some(SOURCE));
    let warnings: Vec<String> =
        serde_json::from_str(&meta(&db, "warnings").expect("warnings")).expect("json warnings");
    assert_eq!(
        warnings,
        [
            "unknown message type code 42 (1)".to_string(),
            "say \"hi\"".to_string(),
        ]
    );
    assert_eq!(mode(&db), 0o600);
    assert_eq!(mode(&dir.path().join("index.lock")), 0o600);
}

#[test]
fn out_of_scope_chats_are_absent() {
    let dir = temp_dir();
    let mut batch = batch(
        vec![
            chat(1, ADA, "direct", Some("Ada")),
            chat(2, BOB, "direct", Some("Bob")),
            chat(3, GROUP, "group", Some("José")),
            chat(4, FAMILY, "group", Some("Family")),
            chat(5, ZOE, "direct", Some("Zoe")),
        ],
        vec![person(ADA, Some("Ada Lovelace"), Some("A"))],
        vec![
            text_message(1, 1, 10, "keep-ada"),
            text_message(50, 2, 11, "drop-bob"),
            text_message(3, 3, 12, "drop-jose"),
            text_message(4, 4, 13, "drop-family"),
            text_message(5, 5, 14, "keep-zoe"),
        ],
    );
    batch.warnings = vec!["from decode".to_string()];
    let scope = scope(
        ScopeMode::All,
        &["ada", "bob", "josé", FAMILY],
        &[],
        &["missing-allow"],
    );

    full(&job(dir.path(), &batch, &scope)).expect("full sync");

    let db = dir.path().join("index.db");
    let chats = chats_in(&db);
    assert_eq!(chat_ids(&chats), vec![1, 5]);
    expect_chat(
        &chats,
        chat_row(1, ADA, "Ada Lovelace", "direct", 0, Some(10), 1),
    );
    expect_chat(&chats, chat_row(5, ZOE, "Zoe", "direct", 0, Some(14), 1));

    let messages = messages_in(&db);
    assert_eq!(
        messages
            .iter()
            .map(|row| row.text.clone().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["keep-ada".to_string(), "keep-zoe".to_string()]
    );
    assert_eq!(meta(&db, "high_water_pk").as_deref(), Some("50"));
    let warnings: Vec<String> =
        serde_json::from_str(&meta(&db, "warnings").expect("warnings")).expect("json warnings");
    assert_eq!(
        warnings,
        [
            "from decode".to_string(),
            "unknown scope name: ada".to_string(),
            "unknown scope name: missing-allow".to_string(),
        ]
    );
}

#[test]
fn excluded_contact_drops_only_the_direct_chat() {
    let dir = temp_dir();
    let mut dm = text_message(1, 1, 10, "dm-secret");
    dm.sender_jid = Some(CARMEN.to_string());
    let mut group = text_message(2, 2, 20, "group-hello");
    group.sender_jid = Some(CARMEN.to_string());
    let batch = batch(
        vec![
            chat(1, CARMEN, "direct", Some("Carmen")),
            chat(2, GROUP, "group", Some("Family")),
            chat(3, ZOE, "direct", Some("Zoe")),
        ],
        vec![person(CARMEN, None, Some("C"))],
        vec![dm, group, text_message(3, 3, 30, "zoe-stays")],
    );
    let scope = scope(ScopeMode::All, &[], &[CARMEN], &[]);

    full(&job(dir.path(), &batch, &scope)).expect("full sync");

    let db = dir.path().join("index.db");
    let chats = chats_in(&db);
    assert_eq!(chat_ids(&chats), vec![2, 3]);
    let messages = messages_in(&db);
    assert_eq!(
        messages
            .iter()
            .map(|row| row.text.clone().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["group-hello".to_string(), "zoe-stays".to_string()]
    );
    let group_row = message(&messages, 2);
    assert_eq!(group_row.sender_jid.as_deref(), Some(CARMEN));
    expect_person(&people_in(&db), CARMEN, Some("C"), Some("15550009999"), 0);
    assert!(
        messages
            .iter()
            .all(|row| row.text.as_deref() != Some("dm-secret"))
    );
}

#[test]
fn allowlist_keeps_only_matching_chats() {
    let dir = temp_dir();
    let batch = sample_three();
    let listed = scope(ScopeMode::Allowlist, &[], &[], &["BOB", FAMILY]);
    full(&job(dir.path(), &batch, &listed)).expect("allowlist");

    let db = dir.path().join("index.db");
    assert_eq!(chat_ids(&chats_in(&db)), vec![2, 3]);
    assert!(
        messages_in(&db)
            .iter()
            .all(|row| row.text.as_deref() != Some("ada-text"))
    );

    let empty_dir = temp_dir();
    let empty = scope(ScopeMode::Allowlist, &[], &[], &[]);
    full(&job(empty_dir.path(), &batch, &empty)).expect("empty allowlist");
    assert!(chats_in(&empty_dir.path().join("index.db")).is_empty());
    assert!(messages_in(&empty_dir.path().join("index.db")).is_empty());
}

#[test]
fn exclusion_wins_over_allowlist() {
    let dir = temp_dir();
    let batch = batch(
        vec![
            chat(1, ADA, "direct", Some("Ada")),
            chat(2, BOB, "direct", Some("Bob")),
            chat(3, CARA, "direct", Some("Cara")),
        ],
        vec![],
        vec![
            text_message(1, 1, 10, "ada-text"),
            text_message(2, 2, 11, "bob-text"),
            text_message(3, 3, 12, "cara-text"),
        ],
    );
    let scope = scope(ScopeMode::Allowlist, &["bob"], &[], &["Ada", "Bob"]);

    full(&job(dir.path(), &batch, &scope)).expect("full sync");

    let db = dir.path().join("index.db");
    assert_eq!(chat_ids(&chats_in(&db)), vec![1]);
    assert_eq!(
        messages_in(&db)
            .iter()
            .map(|row| row.text.clone().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["ada-text".to_string()]
    );
}

#[test]
fn deleted_text_and_kind_carry_over_from_the_previous_index() {
    let dir = temp_dir();
    let chat = chat(1, ADA, "direct", Some("Ada"));
    let first = batch(
        vec![chat.clone()],
        vec![],
        vec![
            typed_message(1, 10, "alpha", "image"),
            typed_message(2, 11, "beta", "video"),
            typed_message(3, 12, "liveold", "text"),
            typed_message(4, 13, "replaced", "text"),
            typed_message(5, 14, "willstay", "voice"),
        ],
    );
    full(&job(dir.path(), &first, &all_scope())).expect("first full");

    let second = batch(
        vec![chat],
        vec![],
        vec![
            deleted_message(1, 10, None, "deleted"),
            deleted_message(2, 11, None, "deleted"),
            blank_live_message(3, 12),
            deleted_message(4, 13, Some("freshbody"), "deleted"),
            deleted_message(5, 14, None, "deleted"),
        ],
    );
    full(&job(dir.path(), &second, &all_scope())).expect("second full");

    let db = dir.path().join("index.db");
    assert_carried(&db);
    expect_chat(
        &chats_in(&db),
        chat_row(1, ADA, "Ada", "direct", 0, Some(14), 5),
    );

    full(&job(dir.path(), &second, &all_scope())).expect("third full");
    assert_carried(&db);
}

#[test]
fn crash_before_rename_leaves_the_old_index() {
    let dir = temp_dir();
    let original = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(7, 1, 10, "sentinel")],
    );
    full(&job(dir.path(), &original, &all_scope())).expect("original");

    let replacement = batch(
        vec![chat(2, BOB, "direct", Some("Bob"))],
        vec![],
        vec![text_message(8, 2, 20, "replacement")],
    );
    let staged = stage(&job(dir.path(), &replacement, &all_scope())).expect("stage");
    let db = dir.path().join("index.db");
    let staged_db = dir.path().join("index.db.new");
    assert!(staged_db.is_file());
    assert_eq!(message_ids(&messages_in(&db)), vec![7]);
    assert_eq!(message_ids(&messages_in(&staged_db)), vec![8]);

    drop(staged);

    assert!(!staged_db.exists());
    assert!(!sidecar(&staged_db, "-wal").exists());
    assert!(!sidecar(&staged_db, "-shm").exists());
    assert_eq!(message_ids(&messages_in(&db)), vec![7]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("sentinel"));

    full(&job(dir.path(), &replacement, &all_scope())).expect("retry after crash");
    assert_eq!(message_ids(&messages_in(&db)), vec![8]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("replacement"));
}

#[test]
fn failed_sync_leaves_the_old_index() {
    let dir = temp_dir();
    let original = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(7, 1, 10, "sentinel")],
    );
    full(&job(dir.path(), &original, &all_scope())).expect("original");

    let broken = batch(
        vec![chat(2, BOB, "widget", Some("Bob"))],
        vec![],
        vec![text_message(8, 2, 20, "should-not-land")],
    );
    let err = full(&job(dir.path(), &broken, &all_scope())).expect_err("bad kind");
    assert_ne!(err.to_string(), "another sync is running");

    let db = dir.path().join("index.db");
    assert_eq!(message_ids(&messages_in(&db)), vec![7]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("sentinel"));

    let new_path = dir.path().join("index.db.new");
    assert!(!new_path.exists(), "a failed sync left index.db.new");
    assert!(!sidecar(&new_path, "-wal").exists());
    assert!(!sidecar(&new_path, "-shm").exists());
    std::fs::write(&new_path, b"GARBAGE_NEW_MARKER").expect("garbage db");
    std::fs::write(sidecar(&new_path, "-wal"), b"GARBAGE_WAL_MARKER").expect("garbage wal");
    std::fs::write(sidecar(&new_path, "-shm"), b"GARBAGE_SHM_MARKER").expect("garbage shm");
    let recovered = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(9, 1, 30, "recovered")],
    );
    full(&job(dir.path(), &recovered, &all_scope())).expect("lock released and garbage replaced");
    assert!(!new_path.exists());
    assert!(!sidecar(&new_path, "-wal").exists());
    assert!(!sidecar(&new_path, "-shm").exists());
    let bytes = std::fs::read(&db).expect("published bytes");
    assert!(!contains_bytes(&bytes, b"GARBAGE_NEW_MARKER"));
    assert!(!contains_bytes(&bytes, b"GARBAGE_WAL_MARKER"));
    assert!(!contains_bytes(&bytes, b"should-not-land"));
    assert_eq!(message_ids(&messages_in(&db)), vec![9]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("recovered"));
}

#[test]
fn second_sync_is_refused_while_the_lock_is_held() {
    let dir = temp_dir();
    let first = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(1, 1, 10, "first")],
    );
    let second = batch(
        vec![chat(2, BOB, "direct", Some("Bob"))],
        vec![],
        vec![text_message(2, 2, 20, "second")],
    );
    let staged = stage(&job(dir.path(), &first, &all_scope())).expect("holds the lock");
    let err = full(&job(dir.path(), &second, &all_scope())).expect_err("second sync");
    assert_eq!(err.to_string(), "another sync is running");

    staged.publish().expect("publish the first sync");
    let db = dir.path().join("index.db");
    assert_eq!(message_ids(&messages_in(&db)), vec![1]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("first"));
}

#[test]
fn deleted_messages_count_toward_msg_count() {
    let dir = temp_dir();
    let batch = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![deleted_message(1, 40, None, "deleted")],
    );
    full(&job(dir.path(), &batch, &all_scope())).expect("full sync");
    let db = dir.path().join("index.db");
    expect_chat(
        &chats_in(&db),
        chat_row(1, ADA, "Ada", "direct", 0, Some(40), 1),
    );
    let messages = messages_in(&db);
    let row = message(&messages, 1);
    assert_eq!(row.deleted, 1);
    assert_eq!(row.text, None);
}

#[test]
fn scope_fingerprint_is_stable_when_lists_are_reordered() {
    let canonical = concat!(
        r#"{"mode":"all","exclude_chats":["B","a"],"exclude_contacts":["m","z"],"#,
        r#""allow_chats":["c","q"]}"#
    );
    let forward = scope(ScopeMode::All, &["a", "B"], &["z", "m"], &["q", "c"]);
    let backward = scope(ScopeMode::All, &["B", "a"], &["m", "z"], &["c", "q"]);
    assert_eq!(synced_scope(&forward), canonical);
    assert_eq!(synced_scope(&backward), canonical);

    let allow = scope(ScopeMode::Allowlist, &[], &[], &["a"]);
    assert_eq!(
        synced_scope(&allow),
        r#"{"mode":"allowlist","exclude_chats":[],"exclude_contacts":[],"allow_chats":["a"]}"#
    );
}

#[test]
fn phone_is_digits_of_a_whatsapp_jid_only() {
    let dir = temp_dir();
    let lid = "123456789@lid";
    let status = "status@s.whatsapp.net";
    let digits = "15551212@s.whatsapp.net";
    let batch = batch(
        vec![
            chat(1, lid, "direct", None),
            chat(2, status, "direct", None),
            chat(3, digits, "direct", None),
        ],
        vec![
            person(lid, None, Some("LidPerson")),
            person(status, None, Some("StatusPerson")),
        ],
        vec![],
    );
    full(&job(dir.path(), &batch, &all_scope())).expect("full sync");
    let people = people_in(&dir.path().join("index.db"));
    expect_person(&people, lid, Some("LidPerson"), None, 0);
    expect_person(&people, status, Some("StatusPerson"), None, 0);
    expect_person(&people, digits, Some("15551212"), Some("15551212"), 0);
}

#[test]
fn unicode_case_fold_matches_scope_names() {
    let dir = temp_dir();
    let batch = batch(
        vec![chat(1, GROUP, "group", Some("José"))],
        vec![],
        vec![text_message(1, 1, 10, "hola")],
    );
    let scope = scope(ScopeMode::All, &["JOSÉ"], &[], &[]);
    full(&job(dir.path(), &batch, &scope)).expect("full sync");
    let db = dir.path().join("index.db");
    assert!(chats_in(&db).is_empty());
    assert!(messages_in(&db).is_empty());
    let warnings: Vec<String> =
        serde_json::from_str(&meta(&db, "warnings").expect("warnings")).expect("json");
    assert!(
        warnings
            .iter()
            .all(|warning| !warning.contains("unknown scope name"))
    );
}

#[test]
fn excluded_chat_text_and_names_are_absent_from_the_file() {
    let direct_jid = "zz-direct-jid@s.whatsapp.net";
    let group_jid = "zz-group-jid@g.us";
    let dir = temp_dir();
    let mut direct_message = text_message(1, 1, 10, "ZzMessageText");
    direct_message.sender_jid = Some(direct_jid.to_string());
    let mut group_message = text_message(2, 2, 20, "ZzGroupText");
    group_message.sender_jid = Some(direct_jid.to_string());
    let batch = batch(
        vec![
            chat(1, direct_jid, "direct", Some("ZzPartnerName")),
            chat(2, group_jid, "group", Some("ZzGroupTitle")),
            chat(3, ZOE, "direct", Some("Zoe")),
        ],
        vec![person(
            direct_jid,
            Some("ZzAddressName"),
            Some("ZzPushName"),
        )],
        vec![
            direct_message,
            group_message,
            text_message(3, 3, 30, "zoe-stays"),
        ],
    );
    let scope = scope(ScopeMode::All, &["zzaddressname", "zzgrouptitle"], &[], &[]);
    full(&job(dir.path(), &batch, &scope)).expect("full sync");

    let db = dir.path().join("index.db");
    assert_eq!(chat_ids(&chats_in(&db)), vec![3]);
    assert!(people_in(&db).iter().all(|row| row.jid != direct_jid));
    let markers = [
        "ZzMessageText",
        "ZzPartnerName",
        "ZzAddressName",
        "ZzPushName",
        direct_jid,
        "ZzGroupTitle",
        "ZzGroupText",
        group_jid,
    ];
    assert_file_omits(&db, &markers);
    for suffix in ["-wal", "-shm"] {
        let path = sidecar(&db, suffix);
        if path.exists() {
            assert_file_omits(&path, &markers);
        }
    }
}

#[test]
fn unreadable_previous_index_still_syncs() {
    sync_over_unreadable_previous(|path| {
        std::fs::write(path, b"this is not a sqlite database").expect("corrupt");
    });
    sync_over_unreadable_previous(|path| {
        std::fs::File::create(path).expect("zero byte");
    });
    sync_over_unreadable_previous(|path| {
        let conn = Connection::open(path).expect("old schema");
        conn.execute_batch(
            "CREATE TABLE message (id INTEGER PRIMARY KEY, text TEXT, deleted INTEGER)",
        )
        .expect("old schema");
    });
    sync_over_unreadable_previous(|path| {
        let conn = Connection::open(path).expect("meta only");
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); \
             INSERT INTO meta (key, value) VALUES ('schema_version', '1')",
        )
        .expect("meta only");
    });
}

#[test]
fn mismatched_schema_version_still_carries_deleted_text() {
    let dir = temp_dir();
    let db = dir.path().join("index.db");
    let conn = Connection::open(&db).expect("previous");
    conn.execute_batch(
        "CREATE TABLE message (
            id INTEGER PRIMARY KEY,
            text TEXT,
            kind TEXT,
            deleted INTEGER
         );
         INSERT INTO message (id, text, kind, deleted)
         VALUES (1, 'kept-across', 'image', 1);
         CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO meta (key, value) VALUES ('schema_version', '999')",
    )
    .expect("previous rows");
    drop(conn);

    let batch = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![deleted_message(1, 10, None, "deleted")],
    );
    full(&job(dir.path(), &batch, &all_scope())).expect("full sync");
    let messages = messages_in(&db);
    let kept = message(&messages, 1);
    assert_eq!(kept.text.as_deref(), Some("kept-across"));
    assert_eq!(kept.kind, "image");
    assert_eq!(kept.deleted, 1);
    let warnings: Vec<String> =
        serde_json::from_str(&meta(&db, "warnings").expect("warnings")).expect("json");
    assert!(
        warnings
            .iter()
            .all(|warning| warning != PREVIOUS_UNREADABLE)
    );
}

#[test]
fn full_sync_drops_a_stale_wal_from_the_previous_index() {
    let dir = temp_dir();
    let original = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(1, 1, 10, "in-main")],
    );
    full(&job(dir.path(), &original, &all_scope())).expect("original");

    let db = dir.path().join("index.db");
    let held = Connection::open(&db).expect("held writer");
    held.pragma_update(None, "wal_autocheckpoint", 0)
        .expect("autocheckpoint");
    held.execute(
        "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
         VALUES (99, 1, 50, 0, 'text', 'wal-only-secret')",
        [],
    )
    .expect("wal frame");

    let replacement = batch(
        vec![chat(2, BOB, "direct", Some("Bob"))],
        vec![],
        vec![text_message(8, 2, 20, "only-new")],
    );
    full(&job(dir.path(), &replacement, &all_scope())).expect("full sync");
    assert!(!sidecar(&db, "-wal").exists());
    assert!(!sidecar(&db, "-shm").exists());
    let bytes = std::fs::read(&db).expect("published bytes");
    assert!(!contains_bytes(&bytes, b"wal-only-secret"));
    assert!(!contains_bytes(&bytes, b"in-main"));
    drop(held);
    assert_eq!(message_ids(&messages_in(&db)), vec![8]);
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("only-new"));
}

fn temp_dir() -> TempDir {
    tempfile::tempdir().expect("temp dir")
}

fn job<'a>(dir: &'a Path, batch: &'a SyncBatch, scope: &'a Scope) -> Full<'a> {
    Full {
        dir,
        batch,
        scope,
        source_path: Some(SOURCE),
        now_unix: NOW,
    }
}

fn all_scope() -> Scope {
    scope(ScopeMode::All, &[], &[], &[])
}

fn scope(
    mode: ScopeMode,
    exclude_chats: &[&str],
    exclude_contacts: &[&str],
    allow: &[&str],
) -> Scope {
    Scope {
        mode,
        exclude_chats: owned(exclude_chats),
        exclude_contacts: owned(exclude_contacts),
        allow_chats: owned(allow),
    }
}

fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn sample_three() -> SyncBatch {
    batch(
        vec![
            chat(1, ADA, "direct", Some("Ada")),
            chat(2, BOB, "direct", Some("Bob")),
            chat(3, FAMILY, "group", Some("Family")),
        ],
        vec![],
        vec![
            text_message(1, 1, 10, "ada-text"),
            text_message(2, 2, 11, "bob-text"),
            text_message(3, 3, 12, "family-text"),
        ],
    )
}

fn chat(pk: i64, jid: &str, kind: &str, partner: Option<&str>) -> SourceChat {
    SourceChat {
        pk,
        jid: jid.to_string(),
        kind: kind.to_string(),
        partner_name: partner.map(str::to_string),
        archived: false,
    }
}

fn person(jid: &str, address: Option<&str>, push: Option<&str>) -> SourcePerson {
    SourcePerson {
        jid: jid.to_string(),
        address_book_name: address.map(str::to_string),
        push_name: push.map(str::to_string),
    }
}

fn typed_message(pk: i64, ts: i64, text: &str, kind: &str) -> SourceMessage {
    let mut message = text_message(pk, 1, ts, text);
    message.kind = kind.to_string();
    message
}

fn deleted_message(pk: i64, ts: i64, text: Option<&str>, kind: &str) -> SourceMessage {
    let mut message = text_message(pk, 1, ts, "placeholder");
    message.text = text.map(str::to_string);
    message.kind = kind.to_string();
    message.source_deleted = true;
    message
}

fn blank_live_message(pk: i64, ts: i64) -> SourceMessage {
    let mut message = text_message(pk, 1, ts, "placeholder");
    message.text = None;
    message
}

fn assert_carried(db: &Path) {
    let messages = messages_in(db);
    let alpha = message(&messages, 1);
    assert_eq!(alpha.text.as_deref(), Some("alpha"));
    assert_eq!(alpha.kind, "image");
    assert_eq!(alpha.deleted, 1);
    let beta = message(&messages, 2);
    assert_eq!(beta.text.as_deref(), Some("beta"));
    assert_eq!(beta.kind, "video");
    assert_eq!(beta.deleted, 1);
    let live = message(&messages, 3);
    assert_eq!(live.text, None);
    assert_eq!(live.kind, "text");
    assert_eq!(live.deleted, 0);
    let fresh = message(&messages, 4);
    assert_eq!(fresh.text.as_deref(), Some("freshbody"));
    assert_eq!(fresh.kind, "deleted");
    assert_eq!(fresh.deleted, 1);
    let stayed = message(&messages, 5);
    assert_eq!(stayed.text.as_deref(), Some("willstay"));
    assert_eq!(stayed.kind, "voice");
    assert_eq!(stayed.deleted, 1);
    assert_eq!(fts_ids(db, "alpha"), vec![1]);
    assert_eq!(fts_ids(db, "beta"), vec![2]);
    assert_eq!(fts_ids(db, "willstay"), vec![5]);
    assert_eq!(fts_ids(db, "freshbody"), vec![4]);
    assert_eq!(fts_ids(db, "liveold"), Vec::<i64>::new());
    assert_eq!(fts_ids(db, "replaced"), Vec::<i64>::new());
}

const PREVIOUS_UNREADABLE: &str =
    "previous index unreadable; text of deleted messages was not carried over";

fn sync_over_unreadable_previous(write_old: impl FnOnce(&Path)) {
    let dir = temp_dir();
    let db = dir.path().join("index.db");
    write_old(&db);
    let batch = batch(
        vec![chat(1, ADA, "direct", Some("Ada"))],
        vec![],
        vec![text_message(1, 1, 10, "new-body")],
    );
    full(&job(dir.path(), &batch, &all_scope())).expect("sync over unreadable previous");
    assert_eq!(messages_in(&db)[0].text.as_deref(), Some("new-body"));
    let warnings: Vec<String> =
        serde_json::from_str(&meta(&db, "warnings").expect("warnings")).expect("json");
    assert!(
        warnings
            .iter()
            .any(|warning| warning == PREVIOUS_UNREADABLE)
    );
}

fn synced_scope(scope: &Scope) -> String {
    let dir = temp_dir();
    let batch = batch(vec![chat(1, ADA, "direct", Some("Ada"))], vec![], vec![]);
    full(&job(dir.path(), &batch, scope)).expect("scope sync");
    meta(&dir.path().join("index.db"), "scope").expect("scope meta")
}

fn sidecar(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    std::path::PathBuf::from(name)
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn assert_file_omits(path: &Path, markers: &[&str]) {
    let bytes = std::fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    for marker in markers {
        assert!(
            !contains_bytes(&bytes, marker.as_bytes()),
            "{} contains {marker}",
            path.display()
        );
    }
}

fn text_message(pk: i64, chat_pk: i64, ts: i64, text: &str) -> SourceMessage {
    SourceMessage {
        pk,
        chat_pk,
        ts,
        outgoing: false,
        sender_jid: None,
        kind: "text".to_string(),
        text: Some(text.to_string()),
        media_name: None,
        media_size: None,
        reply_to_pk: None,
        stanza_id: None,
        source_deleted: false,
    }
}

fn batch(
    chats: Vec<SourceChat>,
    people: Vec<SourcePerson>,
    messages: Vec<SourceMessage>,
) -> SyncBatch {
    SyncBatch {
        chats,
        people,
        messages,
        own_jid: None,
        source_pks_in_window: Vec::new(),
        warnings: Vec::new(),
    }
}

struct ChatRow {
    id: i64,
    jid: String,
    name: String,
    kind: String,
    archived: i64,
    last_msg_ts: Option<i64>,
    msg_count: i64,
}

struct PersonRow {
    jid: String,
    name: Option<String>,
    phone: Option<String>,
    is_me: i64,
}

struct MessageRow {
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

fn chats_in(path: &Path) -> Vec<ChatRow> {
    let conn = open_db(path);
    let mut stmt = conn
        .prepare(
            "SELECT id, jid, name, kind, archived, last_msg_ts, msg_count \
             FROM chat ORDER BY id",
        )
        .expect("prepare chats");
    let rows = stmt
        .query_map([], |row| {
            Ok(ChatRow {
                id: row.get(0)?,
                jid: row.get(1)?,
                name: row.get(2)?,
                kind: row.get(3)?,
                archived: row.get(4)?,
                last_msg_ts: row.get(5)?,
                msg_count: row.get(6)?,
            })
        })
        .expect("query chats");
    rows.map(|row| row.expect("chat row")).collect()
}

fn people_in(path: &Path) -> Vec<PersonRow> {
    let conn = open_db(path);
    let mut stmt = conn
        .prepare("SELECT jid, name, phone, is_me FROM person ORDER BY jid")
        .expect("prepare people");
    let rows = stmt
        .query_map([], |row| {
            Ok(PersonRow {
                jid: row.get(0)?,
                name: row.get(1)?,
                phone: row.get(2)?,
                is_me: row.get(3)?,
            })
        })
        .expect("query people");
    rows.map(|row| row.expect("person row")).collect()
}

fn messages_in(path: &Path) -> Vec<MessageRow> {
    let conn = open_db(path);
    let mut stmt = conn
        .prepare(
            "SELECT id, chat_id, ts, sender_jid, outgoing, kind, text, \
             media_name, media_size, reply_to, stanza_id, deleted \
             FROM message ORDER BY id",
        )
        .expect("prepare messages");
    let rows = stmt
        .query_map([], |row| {
            Ok(MessageRow {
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
        .expect("query messages");
    rows.map(|row| row.expect("message row")).collect()
}

fn open_db(path: &Path) -> Connection {
    open_read_only(path).unwrap_or_else(|err| panic!("open {}: {err}", path.display()))
}

fn meta(path: &Path, key: &str) -> Option<String> {
    let conn = open_db(path);
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .ok()
}

fn fts_ids(path: &Path, term: &str) -> Vec<i64> {
    let conn = open_db(path);
    let mut stmt = conn
        .prepare("SELECT rowid FROM message_fts WHERE message_fts MATCH ?1 ORDER BY rowid")
        .expect("prepare fts");
    let rows = stmt.query_map([term], |row| row.get(0)).expect("query fts");
    rows.map(|row| row.expect("fts row")).collect()
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

fn chat_row(
    id: i64,
    jid: &str,
    name: &str,
    kind: &str,
    archived: i64,
    last_msg_ts: Option<i64>,
    msg_count: i64,
) -> ChatRow {
    ChatRow {
        id,
        jid: jid.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
        archived,
        last_msg_ts,
        msg_count,
    }
}

fn expect_chat(rows: &[ChatRow], expected: ChatRow) {
    let row = rows
        .iter()
        .find(|row| row.id == expected.id)
        .unwrap_or_else(|| panic!("missing chat {}", expected.id));
    assert_eq!(row.jid, expected.jid);
    assert_eq!(row.name, expected.name);
    assert_eq!(row.kind, expected.kind);
    assert_eq!(row.archived, expected.archived);
    assert_eq!(row.last_msg_ts, expected.last_msg_ts);
    assert_eq!(row.msg_count, expected.msg_count);
}

fn expect_person(
    rows: &[PersonRow],
    jid: &str,
    name: Option<&str>,
    phone: Option<&str>,
    is_me: i64,
) {
    let row = rows
        .iter()
        .find(|row| row.jid == jid)
        .unwrap_or_else(|| panic!("missing person {jid}"));
    assert_eq!(row.name.as_deref(), name);
    assert_eq!(row.phone.as_deref(), phone);
    assert_eq!(row.is_me, is_me);
}

fn message(rows: &[MessageRow], id: i64) -> &MessageRow {
    rows.iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("missing message {id}"))
}

fn chat_ids(rows: &[ChatRow]) -> Vec<i64> {
    rows.iter().map(|row| row.id).collect()
}

fn message_ids(rows: &[MessageRow]) -> Vec<i64> {
    rows.iter().map(|row| row.id).collect()
}
