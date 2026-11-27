//! `get_message_context` over the index (FR-019, FR-025).
//!
//! The expected window is the anchor's own chat, ordered by `(ts, id)` with
//! integer comparison. That order is computed here and is not the SQL under test.

use std::cmp::Ordering;

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::context::{Error, Query, get};
use wa_mcp::index::query::messages::{Direction, Media, Message, Sender};
use wa_mcp::index::time::{parse, to_iso};

fn open_index() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_writer(&dir.path().join("index.db")).expect("index");
    (dir, conn)
}

fn insert_chat(conn: &Connection, id: i64, name: &str) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind) VALUES (?1, ?2, ?3, 'direct')",
        (id, format!("{id}@s.whatsapp.net"), name),
    )
    .expect("insert chat");
}

fn insert_person(conn: &Connection, jid: &str, name: Option<&str>) {
    conn.execute(
        "INSERT INTO person (jid, name) VALUES (?1, ?2)",
        (jid, name),
    )
    .expect("insert person");
}

#[derive(Clone, Debug)]
struct MsgRow {
    id: i64,
    chat_id: i64,
    ts: i64,
    sender_jid: Option<String>,
    outgoing: bool,
    kind: String,
    text: Option<String>,
    media_name: Option<String>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    deleted: bool,
}

fn insert_message(conn: &Connection, row: &MsgRow) {
    conn.execute(
        "INSERT INTO message ( \
            id, chat_id, ts, sender_jid, outgoing, kind, text, \
            media_name, media_size, reply_to, deleted \
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        (
            row.id,
            row.chat_id,
            row.ts,
            row.sender_jid.as_deref(),
            i64::from(row.outgoing),
            row.kind.as_str(),
            row.text.as_deref(),
            row.media_name.as_deref(),
            row.media_size,
            row.reply_to,
            i64::from(row.deleted),
        ),
    )
    .expect("insert message");
}

fn message(id: i64, chat_id: i64, ts: i64) -> MsgRow {
    MsgRow {
        id,
        chat_id,
        ts,
        sender_jid: None,
        outgoing: false,
        kind: "text".to_string(),
        text: None,
        media_name: None,
        media_size: None,
        reply_to: None,
        deleted: false,
    }
}

fn ids_of(messages: &[Message]) -> Vec<i64> {
    messages.iter().map(|message| message.id).collect()
}

fn query(message_id: i64, before: Option<u32>, after: Option<u32>) -> Query {
    Query {
        message_id,
        before,
        after,
    }
}

fn assert_unknown(err: &Error, id: i64) {
    match err {
        Error::Unknown(found) if *found == id => {}
        other => panic!("expected unknown {id}, got {other}"),
    }
    assert_eq!(err.to_string(), format!("no indexed message has id {id}"));
}

fn assert_offset_iso(ts: i64, rendered: &str) {
    assert_eq!(rendered, to_iso(ts).expect("iso"));
    assert!(!rendered.ends_with('Z'), "{rendered}");
    let bytes = rendered.as_bytes();
    assert!(bytes.len() > 6, "{rendered}");
    let sign_at = bytes.len() - 6;
    assert!(
        bytes[sign_at] == b'+' || bytes[sign_at] == b'-',
        "{rendered}"
    );
    assert_eq!(bytes[sign_at + 3], b':', "{rendered}");
}

fn assert_chronological(messages: &[Message]) {
    let mut previous: Option<(i64, i64)> = None;
    for message in messages {
        let ts = parse(&message.ts).expect("timestamp");
        let key = (ts, message.id);
        if let Some(previous) = previous {
            assert!(
                previous < key,
                "order is not (ts, id): {previous:?} then {key:?}"
            );
        }
        previous = Some(key);
    }
}

#[test]
fn middle_anchor_keeps_its_chat_and_orders_by_time_then_id() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_chat(&conn, 2, "Other");
    // Inserted out of order. Chronological order in chat 1 is 50, 10, 40, 20, 30.
    for (id, ts) in [(30, 50), (50, 10), (20, 40), (10, 20), (40, 30)] {
        insert_message(&conn, &message(id, 1, ts));
    }
    // Sits between id 10 (ts 20) and id 40 (ts 30) in time, in another chat.
    insert_message(&conn, &message(15, 2, 25));

    let window = get(&conn, &query(40, Some(2), Some(1))).expect("window");
    assert_eq!(window.anchor_id, 40);
    assert_eq!(ids_of(&window.messages), vec![50, 10, 40, 20]);
    assert!(window.messages.iter().all(|message| message.chat_id == 1));
    assert_chronological(&window.messages);
}

#[test]
fn anchor_at_chat_start_has_no_messages_before() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for (id, ts) in [(8, 300), (3, 100), (5, 200)] {
        insert_message(&conn, &message(id, 1, ts));
    }
    insert_message(&conn, &message(9, 1, 50));

    let window = get(&conn, &query(9, Some(5), Some(1))).expect("window");
    assert_eq!(window.anchor_id, 9);
    assert_eq!(ids_of(&window.messages), vec![9, 3]);
    assert_chronological(&window.messages);
}

#[test]
fn anchor_at_chat_end_has_no_messages_after() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for (id, ts) in [(4, 40), (1, 10), (2, 20), (7, 70)] {
        insert_message(&conn, &message(id, 1, ts));
    }

    let window = get(&conn, &query(7, Some(2), Some(5))).expect("window");
    assert_eq!(window.anchor_id, 7);
    assert_eq!(ids_of(&window.messages), vec![2, 4, 7]);
    assert_chronological(&window.messages);
}

#[test]
fn unknown_message_id_is_a_typed_error() {
    let (_dir, conn) = open_index();
    let missing = get(&conn, &query(4, Some(1), Some(1))).expect_err("empty index");
    assert_unknown(&missing, 4);

    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &message(7, 1, 70));
    let still_missing = get(&conn, &query(4, None, None)).expect_err("other id");
    assert_unknown(&still_missing, 4);

    let window = get(&conn, &query(7, Some(3), Some(3))).expect("present");
    assert_eq!(window.anchor_id, 7);
    assert_eq!(ids_of(&window.messages), vec![7]);
}

#[test]
fn equal_timestamps_break_ties_by_id() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for id in [30, 10, 40, 20] {
        insert_message(&conn, &message(id, 1, 1_700_000_000));
    }

    let around_middle = get(&conn, &query(20, Some(1), Some(2))).expect("middle");
    assert_eq!(ids_of(&around_middle.messages), vec![10, 20, 30, 40]);

    let at_start = get(&conn, &query(10, Some(3), Some(1))).expect("start");
    assert_eq!(ids_of(&at_start.messages), vec![10, 20]);

    let at_end = get(&conn, &query(40, Some(1), Some(3))).expect("end");
    assert_eq!(ids_of(&at_end.messages), vec![30, 40]);
    assert_chronological(&at_end.messages);
}

#[test]
fn omitted_counts_are_five_and_larger_counts_stop_at_fifty() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for id in 1..=120 {
        insert_message(&conn, &message(id, 1, id));
    }

    let defaults = get(&conn, &query(40, None, None)).expect("defaults");
    assert_eq!(defaults.anchor_id, 40);
    assert_eq!(ids_of(&defaults.messages), (35..=45).collect::<Vec<_>>());

    let capped = get(&conn, &query(60, Some(80), Some(80))).expect("capped");
    assert_eq!(ids_of(&capped.messages), (10..=110).collect::<Vec<_>>());
    assert_eq!(capped.messages.len(), 101);
}

#[test]
fn zero_before_and_after_returns_only_the_anchor() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for (id, ts) in [(1, 10), (2, 20), (3, 30)] {
        insert_message(&conn, &message(id, 1, ts));
    }

    let window = get(&conn, &query(2, Some(0), Some(0))).expect("window");
    assert_eq!(window.anchor_id, 2);
    assert_eq!(ids_of(&window.messages), vec![2]);
}

#[test]
fn message_fields_follow_the_chat_message_shape() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 7, "Family");
    insert_person(&conn, "ana@s.whatsapp.net", Some("Ana"));
    insert_person(&conn, "me@s.whatsapp.net", Some("Me"));

    let mut incoming = message(15, 7, 1_700_000_000);
    incoming.sender_jid = Some("ana@s.whatsapp.net".to_string());
    incoming.kind = "image".to_string();
    incoming.text = Some("caption".to_string());
    incoming.media_name = Some("pic.jpg".to_string());
    incoming.media_size = Some(42);
    incoming.reply_to = Some(9);
    incoming.deleted = true;
    insert_message(&conn, &incoming);

    let mut outgoing = message(16, 7, 1_700_000_000);
    outgoing.outgoing = true;
    outgoing.kind = "text".to_string();
    outgoing.text = Some("sent".to_string());
    insert_message(&conn, &outgoing);

    let mut outgoing_with_jid = message(17, 7, 1_700_000_001);
    outgoing_with_jid.outgoing = true;
    outgoing_with_jid.sender_jid = Some("me@s.whatsapp.net".to_string());
    outgoing_with_jid.kind = "other".to_string();
    insert_message(&conn, &outgoing_with_jid);

    let mut bare = message(18, 7, 1_700_000_002);
    bare.kind = "system".to_string();
    insert_message(&conn, &bare);

    let window = get(&conn, &query(16, Some(1), Some(2))).expect("window");
    assert_eq!(window.anchor_id, 16);
    assert_eq!(
        window.messages,
        vec![
            Message {
                id: 15,
                chat_id: 7,
                chat_name: "Family".to_string(),
                ts: to_iso(1_700_000_000).expect("iso"),
                sender: Sender::Other {
                    name: Some("Ana".to_string()),
                    jid: "ana@s.whatsapp.net".to_string(),
                },
                direction: Direction::In,
                kind: "image".to_string(),
                text: Some("caption".to_string()),
                media: Some(Media {
                    name: Some("pic.jpg".to_string()),
                    size: Some(42),
                }),
                reply_to: Some(9),
                deleted: true,
            },
            Message {
                id: 16,
                chat_id: 7,
                chat_name: "Family".to_string(),
                ts: to_iso(1_700_000_000).expect("iso"),
                sender: Sender::Me,
                direction: Direction::Out,
                kind: "text".to_string(),
                text: Some("sent".to_string()),
                media: None,
                reply_to: None,
                deleted: false,
            },
            Message {
                id: 17,
                chat_id: 7,
                chat_name: "Family".to_string(),
                ts: to_iso(1_700_000_001).expect("iso"),
                sender: Sender::Me,
                direction: Direction::Out,
                kind: "other".to_string(),
                text: None,
                media: None,
                reply_to: None,
                deleted: false,
            },
            Message {
                id: 18,
                chat_id: 7,
                chat_name: "Family".to_string(),
                ts: to_iso(1_700_000_002).expect("iso"),
                sender: Sender::Other {
                    name: None,
                    jid: String::new(),
                },
                direction: Direction::In,
                kind: "system".to_string(),
                text: None,
                media: None,
                reply_to: None,
                deleted: false,
            },
        ]
    );
    for message in &window.messages {
        let ts = match message.id {
            15 | 16 => 1_700_000_000,
            17 => 1_700_000_001,
            18 => 1_700_000_002,
            other => panic!("unexpected id {other}"),
        };
        assert_offset_iso(ts, &message.ts);
    }
}

#[derive(Clone, Debug)]
struct ChatRow {
    id: i64,
    name: String,
}

#[derive(Clone, Debug)]
struct PersonRow {
    jid: String,
    name: Option<String>,
}

#[derive(Clone, Debug)]
struct Draft {
    chat_slot: usize,
    ts: i64,
    outgoing: bool,
    sender_mode: u8,
    kind: String,
    text: Option<String>,
    media_name: Option<String>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    deleted: bool,
}

#[derive(Clone, Debug)]
struct Scenario {
    chats: Vec<ChatRow>,
    people: Vec<PersonRow>,
    messages: Vec<MsgRow>,
    anchor_index: usize,
    before: Option<u32>,
    after: Option<u32>,
}

fn ts_strategy() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => (-1_500_000_000i64..2_000_000_000).prop_filter("renderable instant", |ts| {
            to_iso(*ts).is_ok()
        }),
        2 => (0i64..8).prop_filter("renderable instant", |ts| to_iso(*ts).is_ok()),
    ]
}

fn kind_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("text".to_string()),
        Just("image".to_string()),
        Just("video".to_string()),
        Just("audio".to_string()),
        Just("voice".to_string()),
        Just("document".to_string()),
        Just("sticker".to_string()),
        Just("location".to_string()),
        Just("contact".to_string()),
        Just("call".to_string()),
        Just("system".to_string()),
        Just("deleted".to_string()),
        Just("other".to_string()),
        "[a-z]{1,12}",
    ]
}

fn text_strategy() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        2 => Just(None),
        1 => Just(Some(String::new())),
        3 => "[ -~]{0,40}".prop_map(Some),
        1 => Just(Some("reunión %_\\".to_string())),
    ]
}

fn name_strategy() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        1 => Just(None),
        1 => Just(Some(String::new())),
        4 => "[ -~]{1,12}".prop_map(Some),
        1 => Just(Some("Álvaro".to_string())),
    ]
}

fn radius_strategy() -> impl Strategy<Value = Option<u32>> {
    prop_oneof![
        1 => Just(None),
        4 => (0u32..80).prop_map(Some),
    ]
}

fn draft_strategy(chat_count: usize) -> impl Strategy<Value = Draft> {
    (
        0..chat_count,
        ts_strategy(),
        any::<bool>(),
        any::<u8>(),
        kind_strategy(),
        text_strategy(),
        prop_oneof![
            2 => Just(None::<String>),
            1 => "[a-z0-9]{1,8}".prop_map(Some),
        ],
        prop_oneof![2 => Just(None::<i64>), 1 => (0i64..1_000_000).prop_map(Some)],
        prop_oneof![4 => Just(None::<i64>), 1 => (-5i64..20).prop_map(Some)],
        any::<bool>(),
    )
        .prop_map(
            |(
                chat_slot,
                ts,
                outgoing,
                sender_mode,
                kind,
                text,
                media_name,
                media_size,
                reply_to,
                deleted,
            )| {
                Draft {
                    chat_slot,
                    ts,
                    outgoing,
                    sender_mode,
                    kind,
                    text,
                    media_name,
                    media_size,
                    reply_to,
                    deleted,
                }
            },
        )
}

fn scenarios() -> impl Strategy<Value = Scenario> {
    (
        prop_oneof![2 => Just(1usize), 1 => 2usize..4],
        1usize..80,
        radius_strategy(),
        radius_strategy(),
        -1_000_000_000_000i64..1_000_000_000_000,
    )
        .prop_flat_map(|(chat_count, message_count, before, after, id_base)| {
            (
                proptest::collection::vec("[ -~]{0,12}", chat_count),
                proptest::collection::vec(name_strategy(), 0usize..5),
                proptest::collection::vec(draft_strategy(chat_count), message_count),
                Just(id_base),
                0..message_count,
                Just(before),
                Just(after),
            )
        })
        .prop_map(
            |(names, person_names, drafts, id_base, anchor_index, before, after)| {
                let chats = names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| ChatRow {
                        id: i64::try_from(index).expect("chat count") + 1,
                        name,
                    })
                    .collect::<Vec<_>>();
                let people = person_names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| PersonRow {
                        jid: format!("p{index}@s.whatsapp.net"),
                        name,
                    })
                    .collect::<Vec<_>>();
                let messages = drafts
                    .into_iter()
                    .enumerate()
                    .map(|(index, draft)| MsgRow {
                        id: id_base + i64::try_from(index).expect("message count"),
                        chat_id: chats[draft.chat_slot].id,
                        ts: draft.ts,
                        sender_jid: sender_jid(draft.sender_mode, &people),
                        outgoing: draft.outgoing,
                        kind: draft.kind,
                        text: draft.text,
                        media_name: draft.media_name,
                        media_size: draft.media_size,
                        reply_to: draft.reply_to,
                        deleted: draft.deleted,
                    })
                    .collect::<Vec<_>>();
                Scenario {
                    chats,
                    people,
                    messages,
                    anchor_index,
                    before,
                    after,
                }
            },
        )
}

fn sender_jid(mode: u8, people: &[PersonRow]) -> Option<String> {
    match mode % 5 {
        0 => None,
        1 => people.first().map(|person| person.jid.clone()),
        2 => people
            .get(people.len() / 2)
            .map(|person| person.jid.clone()),
        3 => Some(format!("ghost-{mode}@s.whatsapp.net")),
        _ => people.last().map(|person| person.jid.clone()),
    }
}

/// Count requested on one side of the anchor. `None` is 5. Above 50 stops at 50.
fn capped(count: Option<u32>) -> usize {
    match count {
        Some(count) => usize::try_from(count.min(50)).expect("count"),
        None => 5,
    }
}

fn ordered_chat(rows: &[MsgRow], chat_id: i64) -> Vec<&MsgRow> {
    let mut same: Vec<&MsgRow> = rows.iter().filter(|row| row.chat_id == chat_id).collect();
    same.sort_by(|left, right| match left.ts.cmp(&right.ts) {
        Ordering::Equal => left.id.cmp(&right.id),
        other => other,
    });
    same
}

fn expected_ids(scenario: &Scenario) -> Vec<i64> {
    let anchor = &scenario.messages[scenario.anchor_index];
    let same = ordered_chat(&scenario.messages, anchor.chat_id);
    let position = same
        .iter()
        .position(|row| row.id == anchor.id)
        .expect("anchor");
    let start = position.saturating_sub(capped(scenario.before));
    let end = (position + 1 + capped(scenario.after)).min(same.len());
    same[start..end].iter().map(|row| row.id).collect()
}

fn expected_message(row: &MsgRow, scenario: &Scenario) -> Message {
    let chat_name = scenario
        .chats
        .iter()
        .find(|chat| chat.id == row.chat_id)
        .expect("chat")
        .name
        .clone();
    let sender = if row.outgoing {
        Sender::Me
    } else {
        let name = row.sender_jid.as_ref().and_then(|jid| {
            scenario
                .people
                .iter()
                .find(|person| person.jid == *jid)
                .and_then(|person| person.name.clone())
        });
        Sender::Other {
            name,
            jid: row.sender_jid.clone().unwrap_or_default(),
        }
    };
    let media = match (&row.media_name, row.media_size) {
        (None, None) => None,
        (name, size) => Some(Media {
            name: name.clone(),
            size,
        }),
    };
    Message {
        id: row.id,
        chat_id: row.chat_id,
        chat_name,
        ts: to_iso(row.ts).expect("iso"),
        sender,
        direction: if row.outgoing {
            Direction::Out
        } else {
            Direction::In
        },
        kind: row.kind.clone(),
        text: row.text.clone(),
        media,
        reply_to: row.reply_to,
        deleted: row.deleted,
    }
}

fn insert_scenario(conn: &Connection, scenario: &Scenario) {
    for chat in &scenario.chats {
        insert_chat(conn, chat.id, &chat.name);
    }
    for person in &scenario.people {
        insert_person(conn, &person.jid, person.name.as_deref());
    }
    for row in &scenario.messages {
        insert_message(conn, row);
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn window_matches_an_independent_chronological_slice(scenario in scenarios()) {
        let (_dir, conn) = open_index();
        insert_scenario(&conn, &scenario);
        let anchor = &scenario.messages[scenario.anchor_index];
        let window = get(
            &conn,
            &query(anchor.id, scenario.before, scenario.after),
        )
        .expect("window");
        let expected = expected_ids(&scenario);
        assert_eq!(window.anchor_id, anchor.id);
        assert_eq!(ids_of(&window.messages), expected);
        assert!(
            window.messages.iter().any(|message| message.id == anchor.id),
            "anchor {} missing from {:?}",
            anchor.id,
            ids_of(&window.messages)
        );
        assert_eq!(window.messages.len(), expected.len());
        for message in &window.messages {
            let row = scenario
                .messages
                .iter()
                .find(|row| row.id == message.id)
                .expect("source row");
            assert_eq!(message, &expected_message(row, &scenario));
            assert_eq!(message.chat_id, anchor.chat_id);
            assert_offset_iso(row.ts, &message.ts);
        }
        assert_chronological(&window.messages);
    }

    #[test]
    fn an_absent_id_is_unknown(
        present in proptest::collection::vec(-1_000_000i64..1_000_000, 0..12),
        missing in -2_000_000i64..2_000_000,
    ) {
        let mut ids = present;
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|id| *id != missing);
        let (_dir, conn) = open_index();
        if !ids.is_empty() {
            insert_chat(&conn, 1, "Family");
            for id in &ids {
                insert_message(&conn, &message(*id, 1, *id));
            }
        }
        let err = get(&conn, &query(missing, Some(1), Some(1))).expect_err("missing");
        assert_unknown(&err, missing);
    }
}
