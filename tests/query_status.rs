//! Sync status over the index (FR-022).
//!
//! Counts, the message span, and age are computed in this file from the rows
//! inserted below. That arithmetic is not the SQL under test. Timestamps are
//! compared with `index::time::to_iso` (numeric offset, never `Z`).

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::open_read_only;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::status::{Error, Status, get};
use wa_mcp::index::time::to_iso;

const TEXT_SENTINEL: &str = "SECRET-TEXT-must-not-leak-into-sync-status-output";
const SCOPE_SENTINEL: &str = "HIDDEN-CHAT-NAME-that-warnings-cannot-hold-xxxx";
const SOURCE_SENTINEL: &str = "source-path-must-not-appear-in-status-output";

fn open_index() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_writer(&dir.path().join("index.db")).expect("index");
    (dir, conn)
}

fn insert_meta(conn: &Connection, key: &str, value: &str) {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)",
        (key, value),
    )
    .expect("insert meta");
}

fn insert_chat(conn: &Connection, id: i64, archived: bool, msg_count: i64) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind, archived, msg_count) \
         VALUES (?1, ?2, ?3, 'direct', ?4, ?5)",
        (
            id,
            format!("{id}@s.whatsapp.net"),
            format!("chat {id}"),
            i64::from(archived),
            msg_count,
        ),
    )
    .expect("insert chat");
}

fn insert_message(conn: &Connection, id: i64, chat_id: i64, ts: i64, deleted: bool) {
    conn.execute(
        "INSERT INTO message (id, chat_id, ts, outgoing, kind, text, deleted) \
         VALUES (?1, ?2, ?3, 0, 'text', ?4, ?5)",
        (id, chat_id, ts, TEXT_SENTINEL, i64::from(deleted)),
    )
    .expect("insert message");
}

fn scope_json() -> String {
    format!(
        r#"{{"mode":"all","exclude_chats":["{SCOPE_SENTINEL}"],"exclude_contacts":["9@s.whatsapp.net"]}}"#
    )
}

/// JSON array of strings, written here rather than by the parser under test.
fn json_array(values: &[String]) -> String {
    let mut out = String::from('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&json_string(value));
    }
    out.push(']');
    out
}

fn json_string(value: &str) -> String {
    let mut out = String::from('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", u32::from(ch)));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn assert_private(status: &Status) {
    let rendered = format!("{status:?}");
    assert!(!rendered.contains(TEXT_SENTINEL), "{rendered}");
    assert!(!rendered.contains(SCOPE_SENTINEL), "{rendered}");
    assert!(!rendered.contains(SOURCE_SENTINEL), "{rendered}");
}

fn assert_iso(rendered: &str, ts: i64) {
    assert_eq!(rendered, to_iso(ts).expect("instant renders"));
    let bytes = rendered.as_bytes();
    assert_eq!(bytes.len(), 25, "{rendered}");
    assert_eq!(bytes[10], b'T');
    assert!(bytes[19] == b'+' || bytes[19] == b'-', "{rendered}");
    assert_eq!(bytes[22], b':');
    assert_ne!(bytes[19], b'Z');
}

#[test]
fn empty_index_has_no_times_and_zero_counts() {
    let (_dir, conn) = open_index();
    let status = get(&conn, 1_700_000_000).expect("status");
    assert_eq!(
        status,
        Status {
            last_sync_at: None,
            newest_message_at: None,
            oldest_message_at: None,
            chats: 0,
            messages: 0,
            index_age_seconds: None,
            warnings: Vec::new(),
        }
    );
}

#[test]
fn reports_span_counts_age_and_stored_warnings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("index.db");
    let warnings = vec![
        "unknown message type code 99 (3 messages)".to_string(),
        "b".to_string(),
        "a".to_string(),
        "same".to_string(),
        "same".to_string(),
    ];
    let now = 1_700_000_125;
    let synced = 1_700_000_000;
    let writer = open_writer(&path).expect("index");
    insert_chat(&writer, 1, false, 50);
    insert_chat(&writer, 2, true, 50);
    insert_message(&writer, 1, 1, 1_700_000_050, false);
    insert_message(&writer, 2, 1, 1_700_000_050, true);
    insert_message(&writer, 3, 2, -5, false);
    insert_meta(&writer, "last_sync_unix", &synced.to_string());
    insert_meta(&writer, "warnings", &json_array(&warnings));
    insert_meta(&writer, "scope", &scope_json());
    insert_meta(&writer, "source_path", SOURCE_SENTINEL);
    insert_meta(&writer, "high_water_pk", "8675309");
    let status = get(&writer, now).expect("status");
    drop(writer);

    assert_eq!(
        status.chats, 2,
        "archived chats count; msg_count is not a sum"
    );
    assert_eq!(status.messages, 3, "deleted messages stay in the count");
    assert_eq!(status.warnings, warnings);
    assert_eq!(status.index_age_seconds, Some(125));
    let last_sync_at = status.last_sync_at.as_deref().expect("last sync");
    let newest = status.newest_message_at.as_deref().expect("newest");
    let oldest = status.oldest_message_at.as_deref().expect("oldest");
    assert_iso(last_sync_at, synced);
    assert_iso(newest, 1_700_000_050);
    assert_iso(oldest, -5);
    assert_private(&status);

    let reader = open_read_only(&path).expect("read");
    assert_eq!(get(&reader, now).expect("read status"), status);
}

#[test]
fn chats_without_messages_have_no_span() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 4, false, 9);
    insert_meta(&conn, "last_sync_unix", "100");
    insert_meta(&conn, "scope", &scope_json());
    let status = get(&conn, 100).expect("status");
    assert_eq!(status.chats, 1);
    assert_eq!(status.messages, 0);
    assert_eq!(status.index_age_seconds, Some(0));
    assert!(status.newest_message_at.is_none());
    assert!(status.oldest_message_at.is_none());
    assert_iso(status.last_sync_at.as_deref().expect("last sync"), 100);
    assert!(status.warnings.is_empty());
    assert_private(&status);
}

#[test]
fn a_clock_behind_the_sync_reports_age_zero() {
    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", "100");
    let status = get(&conn, 40).expect("status");
    assert_eq!(status.index_age_seconds, Some(0));
}

#[test]
fn age_stays_in_range_when_the_difference_does_not_fit() {
    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", "-1");
    let future = get(&conn, i64::MAX).expect("future");
    assert_eq!(future.index_age_seconds, Some(i64::MAX));

    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", "0");
    let past = get(&conn, i64::MIN).expect("past");
    assert_eq!(past.index_age_seconds, Some(0));
}

#[test]
fn spaced_warnings_keep_their_stored_order() {
    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", "0");
    insert_meta(&conn, "warnings", r#" [ "b" , "a" ] "#);
    insert_meta(&conn, "scope", &scope_json());
    let status = get(&conn, 0).expect("status");
    assert_eq!(status.warnings, vec!["b".to_string(), "a".to_string()]);
    assert_private(&status);
}

#[test]
fn invalid_meta_is_an_error_and_does_not_reveal_scope() {
    let cases = [
        ("last_sync_unix", "12.5", true),
        ("last_sync_unix", " 10", true),
        ("last_sync_unix", "", true),
        ("warnings", "not-json", false),
        ("warnings", "[1]", false),
        ("warnings", r#"{"exclude_chats":["x"]}"#, false),
    ];
    for (key, value, last_sync) in cases {
        let (_dir, conn) = open_index();
        if key != "last_sync_unix" {
            insert_meta(&conn, "last_sync_unix", "0");
        }
        insert_meta(&conn, key, value);
        insert_meta(&conn, "scope", &scope_json());
        insert_meta(&conn, "source_path", SOURCE_SENTINEL);
        let err = get(&conn, 0).expect_err(value);
        if last_sync {
            assert!(matches!(err, Error::LastSync(ref raw) if raw == value));
        } else {
            assert!(matches!(err, Error::Warnings(_)));
        }
        let shown = err.to_string();
        assert!(!shown.contains(SCOPE_SENTINEL), "{shown}");
        assert!(!shown.contains(SOURCE_SENTINEL), "{shown}");
        assert!(!shown.contains(TEXT_SENTINEL), "{shown}");
    }
}

#[test]
fn an_unrepresentable_timestamp_is_an_error() {
    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", "0");
    insert_chat(&conn, 1, false, 0);
    insert_message(&conn, 1, 1, i64::MAX, false);
    let err = get(&conn, 0).expect_err("message time");
    assert!(matches!(err, Error::Time(_)));

    let (_dir, conn) = open_index();
    insert_meta(&conn, "last_sync_unix", &i64::MAX.to_string());
    let err = get(&conn, 0).expect_err("sync time");
    assert!(matches!(err, Error::Time(_)));
}

#[derive(Clone, Debug)]
struct Draft {
    ts: i64,
    deleted: bool,
    chat_index: usize,
}

#[derive(Clone, Debug)]
struct World {
    archived: Vec<bool>,
    decoy_counts: Vec<i64>,
    messages: Vec<Draft>,
    warnings: Option<Vec<String>>,
    synced: Option<i64>,
    now: i64,
}

fn renderable_ts() -> impl Strategy<Value = i64> {
    (-2_000_000_000i64..4_000_000_000).prop_filter("renderable instant", |ts| to_iso(*ts).is_ok())
}

fn warning_text() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "[ -~]{0,40}",
        1 => Just(String::new()),
        1 => Just("unknown message type code 99 (3 messages)".to_string()),
        1 => Just("scope".to_string()),
        1 => Just("réunion".to_string()),
        1 => Just("a\\\"b".to_string()),
        1 => Just("line\nbreak".to_string()),
    ]
}

fn world_strategy() -> impl Strategy<Value = World> {
    (0usize..8, 0usize..20)
        .prop_flat_map(|(chats, messages)| {
            let messages = if chats == 0 { 0 } else { messages };
            let chat_index = if chats == 0 { 0..1 } else { 0..chats };
            (
                proptest::collection::vec(any::<bool>(), chats),
                proptest::collection::vec(100_000i64..200_000, chats),
                proptest::collection::vec(
                    (renderable_ts(), any::<bool>(), chat_index).prop_map(
                        |(ts, deleted, chat_index)| Draft {
                            ts,
                            deleted,
                            chat_index,
                        },
                    ),
                    messages,
                ),
                prop_oneof![
                    1 => Just(None),
                    3 => proptest::collection::vec(warning_text(), 0..6).prop_map(Some),
                ],
                prop_oneof![1 => Just(None), 3 => renderable_ts().prop_map(Some)],
                -2_000_000_000i64..4_000_000_000,
            )
        })
        .prop_map(
            |(archived, decoy_counts, messages, warnings, synced, now)| World {
                archived,
                decoy_counts,
                messages,
                warnings,
                synced,
                now,
            },
        )
}

fn load(conn: &Connection, world: &World) {
    for (index, archived) in world.archived.iter().enumerate() {
        let id = i64::try_from(index).expect("chat count") + 1;
        insert_chat(conn, id, *archived, world.decoy_counts[index]);
    }
    for (index, message) in world.messages.iter().enumerate() {
        let id = i64::try_from(index).expect("message count") + 1;
        let chat_id = i64::try_from(message.chat_index).expect("chat index") + 1;
        insert_message(conn, id, chat_id, message.ts, message.deleted);
    }
    if let Some(synced) = world.synced {
        insert_meta(conn, "last_sync_unix", &synced.to_string());
    }
    if let Some(warnings) = &world.warnings {
        insert_meta(conn, "warnings", &json_array(warnings));
    }
    insert_meta(conn, "scope", &scope_json());
    insert_meta(conn, "source_path", SOURCE_SENTINEL);
    insert_meta(conn, "high_water_pk", "8675309");
}

/// Age is the non-negative difference. Inside the generated range the
/// difference fits in `i64`, so this is ordinary subtraction.
fn expected_age(now: i64, synced: Option<i64>) -> Option<i64> {
    match synced {
        None => None,
        Some(synced) if now >= synced => Some(now - synced),
        Some(_) => Some(0),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn summary_matches_the_inserted_rows(world in world_strategy()) {
        let (_dir, conn) = open_index();
        load(&conn, &world);
        let status = get(&conn, world.now).expect("status");

        let chat_count = i64::try_from(world.archived.len()).expect("chats");
        let message_count = i64::try_from(world.messages.len()).expect("messages");
        if chat_count > 0 {
            let decoy: i64 = world.decoy_counts.iter().sum();
            prop_assert_ne!(decoy, message_count);
        }
        prop_assert_eq!(status.chats, chat_count);
        prop_assert_eq!(status.messages, message_count);

        let oldest = world.messages.iter().map(|message| message.ts).min();
        let newest = world.messages.iter().map(|message| message.ts).max();
        let expected_oldest = oldest.map(|ts| to_iso(ts).expect("oldest"));
        let expected_newest = newest.map(|ts| to_iso(ts).expect("newest"));
        let expected_sync = world.synced.map(|ts| to_iso(ts).expect("sync"));
        prop_assert_eq!(&status.oldest_message_at, &expected_oldest);
        prop_assert_eq!(&status.newest_message_at, &expected_newest);
        prop_assert_eq!(&status.last_sync_at, &expected_sync);
        prop_assert_eq!(status.index_age_seconds, expected_age(world.now, world.synced));
        let expected_warnings = world.warnings.clone().unwrap_or_default();
        prop_assert_eq!(&status.warnings, &expected_warnings);
        let rendered = format!("{status:?}");
        prop_assert!(!rendered.contains(TEXT_SENTINEL));
        prop_assert!(!rendered.contains(SCOPE_SENTINEL));
        prop_assert!(!rendered.contains(SOURCE_SENTINEL));
    }
}
