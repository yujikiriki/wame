//! `get_chat_messages` over the index (FR-017, FR-024, FR-025).
//!
//! Expected orders are sorted in this file. That sort is not the SQL under test.

use std::cmp::Ordering;

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::chatref::ChatRef;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::messages::{
    Direction, Error, Filter, Key, Media, Message, Order, Sender, SenderFilter, list,
};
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

/// Page until the cursor ends. `expected` is the full id order.
fn assert_paged_ids(conn: &Connection, chat: &ChatRef<'_>, base: &Filter, expected: &[i64]) {
    let limit = base.limit.unwrap_or(50) as usize;
    assert!(limit > 0, "this helper walks a positive page size");
    let mut cursor = None;
    let mut offset = 0;
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps <= expected.len() + 1, "paging did not end");
        let page = list(
            conn,
            chat,
            &Filter {
                cursor,
                ..base.clone()
            },
        )
        .expect("page");
        if offset == expected.len() {
            assert!(page.messages.is_empty());
            assert!(page.next.is_none());
            break;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(ids_of(&page.messages), expected[offset..end]);
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none());
            break;
        }
        let next = page.next.expect("cursor when rows remain");
        assert_eq!(next.order, base.order);
        assert_eq!(next.id, expected[offset - 1]);
        let last = page.messages.last().expect("last row");
        assert_eq!(parse(&last.ts).expect("cursor ts"), next.ts);
        cursor = Some(next);
    }
}

#[test]
fn empty_chat_returns_no_messages() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    let page = list(&conn, &ChatRef::Id(1), &Filter::default()).expect("page");
    assert!(page.messages.is_empty());
    assert!(page.next.is_none());
}

#[test]
fn unknown_chat_is_the_chatref_error() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    let missing = list(&conn, &ChatRef::Id(9), &Filter::default()).expect_err("missing id");
    let shown = missing.to_string();
    assert!(shown.contains("list_chats"), "{shown}");
    assert!(matches!(missing, Error::Chat(_)));

    let blank = list(&conn, &ChatRef::Name("  "), &Filter::default()).expect_err("blank");
    assert!(matches!(blank, Error::Chat(_)));
    assert!(blank.to_string().contains("list_chats"));
}

#[test]
fn chat_name_resolution_picks_one_chat() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Anna");
    insert_chat(&conn, 2, "Annette");
    insert_chat(&conn, 3, "Bob");
    insert_chat(&conn, 4, "1");
    insert_message(&conn, &message(10, 1, 10));
    insert_message(&conn, &message(20, 2, 20));
    insert_message(&conn, &message(30, 3, 30));
    insert_message(&conn, &message(40, 4, 40));

    let ambiguous = list(&conn, &ChatRef::Name("Ann"), &Filter::default()).expect_err("prefix");
    let shown = ambiguous.to_string();
    match &ambiguous {
        Error::Chat(error) => {
            assert_eq!(shown, error.to_string());
            assert_eq!(
                error
                    .candidates
                    .iter()
                    .map(|candidate| candidate.name.as_str())
                    .collect::<Vec<_>>(),
                vec!["Anna", "Annette"]
            );
        }
        other => panic!("expected chat error, got {other}"),
    }

    let exact = list(&conn, &ChatRef::Name("annette"), &Filter::default()).expect("exact");
    assert_eq!(ids_of(&exact.messages), vec![20]);

    let prefix = list(&conn, &ChatRef::Name("bo"), &Filter::default()).expect("prefix");
    assert_eq!(ids_of(&prefix.messages), vec![30]);

    let by_id = list(&conn, &ChatRef::Id(1), &Filter::default()).expect("id");
    assert_eq!(ids_of(&by_id.messages), vec![10]);
    assert_eq!(by_id.messages[0].chat_name, "Anna");

    let numeric_name = list(&conn, &ChatRef::Name("1"), &Filter::default()).expect("name 1");
    assert_eq!(ids_of(&numeric_name.messages), vec![40]);
}

#[test]
fn order_is_ts_then_id_and_desc_is_the_reverse() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_chat(&conn, 2, "Other");
    for (id, ts) in [(5, 100), (1, 100), (9, 100), (4, 50), (8, 200)] {
        insert_message(&conn, &message(id, 1, ts));
    }
    insert_message(&conn, &message(3, 2, 100));

    let asc = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("asc");
    assert_eq!(ids_of(&asc.messages), vec![4, 1, 5, 9, 8]);
    assert!(asc.next.is_none());
    assert_eq!(asc.messages[0].direction, Direction::In);

    let desc = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            order: Order::Desc,
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("desc");
    assert_eq!(ids_of(&desc.messages), vec![8, 9, 5, 1, 4]);
}

#[test]
fn date_bounds_are_inclusive_then_exclusive() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for (id, ts) in [(1, -5), (2, 0), (3, 10), (4, 20), (5, 30)] {
        insert_message(&conn, &message(id, 1, ts));
    }
    let selected = |after, before| {
        list(
            &conn,
            &ChatRef::Id(1),
            &Filter {
                after,
                before,
                limit: Some(10),
                ..Filter::default()
            },
        )
        .expect("page")
    };
    assert_eq!(ids_of(&selected(Some(0), Some(20)).messages), vec![2, 3]);
    assert_eq!(ids_of(&selected(Some(10), None).messages), vec![3, 4, 5]);
    assert_eq!(ids_of(&selected(None, Some(10)).messages), vec![1, 2]);
    assert!(selected(Some(20), Some(20)).messages.is_empty());
    assert_eq!(ids_of(&selected(Some(-5), Some(-4)).messages), vec![1]);
}

#[test]
fn sender_filters_are_me_jid_or_folded_name() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_person(&conn, "ana@s.whatsapp.net", Some("Ana"));
    insert_person(&conn, "bo@s.whatsapp.net", Some("Bo"));
    insert_person(&conn, "me@s.whatsapp.net", Some("me"));
    insert_person(&conn, "wild@s.whatsapp.net", Some("%"));
    let mut ana = message(1, 1, 1);
    ana.sender_jid = Some("ana@s.whatsapp.net".to_string());
    ana.text = Some("from ana".to_string());
    let mut bo = message(2, 1, 2);
    bo.sender_jid = Some("bo@s.whatsapp.net".to_string());
    let mut mine = message(3, 1, 3);
    mine.outgoing = true;
    let mut named_me = message(4, 1, 4);
    named_me.sender_jid = Some("me@s.whatsapp.net".to_string());
    let mut wild = message(5, 1, 5);
    wild.sender_jid = Some("wild@s.whatsapp.net".to_string());
    let mut ana_out = message(6, 1, 6);
    ana_out.outgoing = true;
    ana_out.sender_jid = Some("ana@s.whatsapp.net".to_string());
    for row in [&ana, &bo, &mine, &named_me, &wild, &ana_out] {
        insert_message(&conn, row);
    }

    let selected = |sender| {
        ids_of(
            &list(
                &conn,
                &ChatRef::Id(1),
                &Filter {
                    sender,
                    limit: Some(10),
                    ..Filter::default()
                },
            )
            .expect("page")
            .messages,
        )
    };
    assert_eq!(selected(Some(SenderFilter::Me)), vec![3, 6]);
    assert_eq!(
        selected(Some(SenderFilter::Jid("ana@s.whatsapp.net".into()))),
        vec![1, 6]
    );
    assert_eq!(
        selected(Some(SenderFilter::Jid("ANA@s.whatsapp.net".into()))),
        Vec::<i64>::new()
    );
    assert_eq!(selected(Some(SenderFilter::Name("Ana".into()))), vec![1, 6]);
    assert_eq!(selected(Some(SenderFilter::Name("ana".into()))), vec![1, 6]);
    assert_eq!(selected(Some(SenderFilter::Name("ANA".into()))), vec![1, 6]);
    assert_eq!(
        selected(Some(SenderFilter::Name("An".into()))),
        Vec::<i64>::new()
    );
    assert!(selected(Some(SenderFilter::Name("Nobody".into()))).is_empty());
    let missing = list(
        &conn,
        &ChatRef::Id(99),
        &Filter {
            sender: Some(SenderFilter::Name("Ana".into())),
            ..Filter::default()
        },
    )
    .expect_err("missing chat");
    assert!(matches!(missing, Error::Chat(_)));
    assert_eq!(selected(Some(SenderFilter::Name("me".into()))), vec![4]);
    assert_eq!(selected(Some(SenderFilter::Name("%".into()))), vec![5]);
    assert_eq!(
        selected(Some(SenderFilter::Jid("wild@s.whatsapp.net".into()))),
        vec![5]
    );

    let ana_page = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            sender: Some(SenderFilter::Jid("ana@s.whatsapp.net".into())),
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("ana");
    assert_eq!(
        ana_page.messages[0].sender,
        Sender::Other {
            name: Some("Ana".to_string()),
            jid: "ana@s.whatsapp.net".to_string(),
        }
    );
    assert_eq!(ana_page.messages[1].sender, Sender::Me);
    assert_eq!(ana_page.messages[1].direction, Direction::Out);
}

#[test]
fn sender_name_matches_unicode_case() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_person(&conn, "a@s.whatsapp.net", Some("álvaro"));
    insert_person(&conn, "b@s.whatsapp.net", Some("ÁLVARO"));
    let mut lower = message(1, 1, 1);
    lower.sender_jid = Some("a@s.whatsapp.net".to_string());
    let mut upper = message(2, 1, 2);
    upper.sender_jid = Some("b@s.whatsapp.net".to_string());
    for row in [&lower, &upper] {
        insert_message(&conn, row);
    }
    let selected = |name: &str| {
        ids_of(
            &list(
                &conn,
                &ChatRef::Id(1),
                &Filter {
                    sender: Some(SenderFilter::Name(name.to_string())),
                    limit: Some(10),
                    ..Filter::default()
                },
            )
            .expect("page")
            .messages,
        )
    };
    assert_eq!(selected("ÁLVARO"), vec![1, 2]);
    assert_eq!(selected("álvaro"), vec![1, 2]);
    assert!(selected("Alvaro").is_empty());
    assert!(selected("Ál").is_empty());
}

#[test]
fn direction_combines_with_sender_and_dates() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_person(&conn, "ana@s.whatsapp.net", Some("Ana"));
    let mut rows = Vec::new();
    for (id, ts, outgoing) in [(1, 10, false), (2, 20, true), (3, 30, false), (4, 40, true)] {
        let mut row = message(id, 1, ts);
        row.outgoing = outgoing;
        if !outgoing {
            row.sender_jid = Some("ana@s.whatsapp.net".to_string());
        }
        rows.push(row);
    }
    for row in &rows {
        insert_message(&conn, row);
    }
    let selected = |direction, sender, after, before| {
        ids_of(
            &list(
                &conn,
                &ChatRef::Id(1),
                &Filter {
                    direction,
                    sender,
                    after,
                    before,
                    limit: Some(10),
                    ..Filter::default()
                },
            )
            .expect("page")
            .messages,
        )
    };
    assert_eq!(selected(Some(Direction::In), None, None, None), vec![1, 3]);
    assert_eq!(selected(Some(Direction::Out), None, None, None), vec![2, 4]);
    assert_eq!(
        selected(Some(Direction::In), Some(SenderFilter::Me), None, None),
        Vec::<i64>::new()
    );
    assert_eq!(
        selected(
            Some(Direction::Out),
            Some(SenderFilter::Me),
            Some(20),
            Some(40)
        ),
        vec![2]
    );
    assert_eq!(
        selected(
            Some(Direction::In),
            Some(SenderFilter::Name("Ana".into())),
            Some(30),
            None
        ),
        vec![3]
    );
}

#[test]
fn message_fields_use_iso_times_and_optional_media() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 7, "Family");
    insert_person(&conn, "ana@s.whatsapp.net", None);
    let mut row = message(15, 7, 1_700_000_000);
    row.sender_jid = Some("ana@s.whatsapp.net".to_string());
    row.kind = "image".to_string();
    row.text = Some("caption".to_string());
    row.media_name = Some("pic.jpg".to_string());
    row.media_size = Some(42);
    row.reply_to = Some(9);
    row.deleted = true;
    insert_message(&conn, &row);
    let mut bare = message(16, 7, 1_700_000_001);
    bare.outgoing = true;
    bare.kind = "other".to_string();
    insert_message(&conn, &bare);

    let page = list(
        &conn,
        &ChatRef::Id(7),
        &Filter {
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(
        page.messages,
        vec![
            Message {
                id: 15,
                chat_id: 7,
                chat_name: "Family".to_string(),
                ts: to_iso(1_700_000_000).expect("iso"),
                sender: Sender::Other {
                    name: None,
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
                ts: to_iso(1_700_000_001).expect("iso"),
                sender: Sender::Me,
                direction: Direction::Out,
                kind: "other".to_string(),
                text: None,
                media: None,
                reply_to: None,
                deleted: false,
            },
        ]
    );
    assert_offset_iso(1_700_000_000, &page.messages[0].ts);
}

#[test]
fn media_name_without_size_is_still_media() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    let mut row = message(1, 1, 0);
    row.media_name = Some("clip".to_string());
    insert_message(&conn, &row);
    let page = list(&conn, &ChatRef::Id(1), &Filter::default()).expect("page");
    assert_eq!(
        page.messages[0].media,
        Some(Media {
            name: Some("clip".to_string()),
            size: None,
        })
    );
    assert_offset_iso(0, &page.messages[0].ts);
}

#[test]
fn cursor_continues_after_the_last_returned_row() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for (id, ts) in [(1, 10), (2, 20), (3, 20), (4, 30)] {
        insert_message(&conn, &message(id, 1, ts));
    }
    let filter = Filter {
        limit: Some(2),
        ..Filter::default()
    };
    assert_paged_ids(&conn, &ChatRef::Id(1), &filter, &[1, 2, 3, 4]);
    assert_paged_ids(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            order: Order::Desc,
            ..filter
        },
        &[4, 3, 2, 1],
    );

    let suffix = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            cursor: Some(Key {
                order: Order::Asc,
                ts: 20,
                id: 2,
            }),
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("suffix");
    assert_eq!(ids_of(&suffix.messages), vec![3, 4]);

    let desc_suffix = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            order: Order::Desc,
            cursor: Some(Key {
                order: Order::Desc,
                ts: 20,
                id: 3,
            }),
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("desc suffix");
    assert_eq!(ids_of(&desc_suffix.messages), vec![2, 1]);

    let mismatch = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            order: Order::Desc,
            cursor: Some(Key {
                order: Order::Asc,
                ts: 20,
                id: 2,
            }),
            ..Filter::default()
        },
    )
    .expect_err("mismatched cursor");
    assert!(matches!(mismatch, Error::Cursor));
}

#[test]
fn omitted_limit_is_fifty_and_larger_requests_stop_at_two_hundred() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for id in 1..=60 {
        insert_message(&conn, &message(id, 1, id));
    }
    let page = list(&conn, &ChatRef::Id(1), &Filter::default()).expect("default");
    assert_eq!(page.messages.len(), 50);
    assert_eq!(page.messages[0].id, 1);
    assert_eq!(page.messages[49].id, 50);
    assert_eq!(
        page.next,
        Some(Key {
            order: Order::Asc,
            ts: 50,
            id: 50,
        })
    );
    let rest = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            cursor: page.next,
            ..Filter::default()
        },
    )
    .expect("rest");
    assert_eq!(ids_of(&rest.messages), (51..=60).collect::<Vec<_>>());
    assert!(rest.next.is_none());

    let none = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            limit: Some(0),
            cursor: Some(Key {
                order: Order::Desc,
                ts: 1,
                id: 1,
            }),
            ..Filter::default()
        },
    )
    .expect_err("cursor checked before an empty page");
    assert!(matches!(none, Error::Cursor));

    let zero = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            limit: Some(0),
            ..Filter::default()
        },
    )
    .expect("zero");
    assert!(zero.messages.is_empty());
    assert!(zero.next.is_none());

    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    for id in 1..=200 {
        insert_message(&conn, &message(id, 1, id));
    }
    let exact = list(
        &conn,
        &ChatRef::Id(1),
        &Filter {
            limit: Some(200),
            ..Filter::default()
        },
    )
    .expect("exact");
    assert_eq!(exact.messages.len(), 200);
    assert!(exact.next.is_none());

    insert_message(&conn, &message(201, 1, 201));
    for limit in [201, 10_000, u32::MAX] {
        let capped = list(
            &conn,
            &ChatRef::Id(1),
            &Filter {
                limit: Some(limit),
                ..Filter::default()
            },
        )
        .expect("capped");
        assert_eq!(capped.messages.len(), 200, "limit {limit}");
        assert_eq!(capped.messages[0].id, 1);
        assert_eq!(capped.messages[199].id, 200);
        assert!(capped.next.is_some());
    }
}

#[test]
fn unrepresentable_timestamp_is_an_error() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &message(1, 1, i64::MAX));
    let err = list(&conn, &ChatRef::Id(1), &Filter::default()).expect_err("ts");
    assert!(matches!(err, Error::Time(_)));
}

#[test]
fn one_thousand_messages_page_both_ways_exactly_once() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_chat(&conn, 2, "Other");
    insert_person(&conn, "ana@s.whatsapp.net", Some("Ana"));
    insert_person(&conn, "bo@s.whatsapp.net", Some("Bo"));
    let mut rows: Vec<MsgRow> = (1..=1000).map(thousand_row).collect();
    for row in &rows {
        insert_message(&conn, row);
    }
    insert_message(&conn, &message(5_000, 2, 100));

    let mut asc_ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    asc_ids.sort_by(|left, right| {
        let left_row = rows.iter().find(|row| row.id == *left).expect("left");
        let right_row = rows.iter().find(|row| row.id == *right).expect("right");
        left_row
            .ts
            .cmp(&right_row.ts)
            .then(left_row.id.cmp(&right_row.id))
    });
    let desc_ids: Vec<i64> = asc_ids.iter().rev().copied().collect();

    let asc_filter = Filter {
        limit: Some(7),
        ..Filter::default()
    };
    let desc_filter = Filter {
        order: Order::Desc,
        ..asc_filter.clone()
    };
    assert_paged_ids(&conn, &ChatRef::Id(1), &asc_filter, &asc_ids);
    assert_paged_ids(&conn, &ChatRef::Id(1), &desc_filter, &desc_ids);

    let asc = collect_messages(&conn, &ChatRef::Id(1), &asc_filter);
    let desc = collect_messages(&conn, &ChatRef::Id(1), &desc_filter);
    assert_eq!(asc.len(), 1000);
    assert_eq!(ids_of(&desc), desc_ids);
    assert_eq!(
        ids_of(&desc),
        ids_of(&asc).into_iter().rev().collect::<Vec<_>>()
    );
    rows.sort_by(|left, right| left.ts.cmp(&right.ts).then(left.id.cmp(&right.id)));
    assert_eq!(rows.len(), asc.len());
    for (message, row) in asc.iter().zip(&rows) {
        assert_eq!(message, &expected_message(row, "Family"));
    }
}

fn collect_messages(conn: &Connection, chat: &ChatRef<'_>, filter: &Filter) -> Vec<Message> {
    let mut cursor = None;
    let mut all = Vec::new();
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps <= 10_000, "paging did not end");
        let page = list(
            conn,
            chat,
            &Filter {
                cursor,
                ..filter.clone()
            },
        )
        .expect("page");
        if page.messages.is_empty() {
            assert!(page.next.is_none());
            break;
        }
        all.extend(page.messages);
        match page.next {
            None => break,
            Some(key) => cursor = Some(key),
        }
    }
    all
}

fn thousand_row(id: i64) -> MsgRow {
    let outgoing = id % 2 == 0;
    let mut row = message(id, 1, id / 3);
    row.outgoing = outgoing;
    row.sender_jid = if outgoing {
        None
    } else if id % 4 == 1 {
        Some("ana@s.whatsapp.net".to_string())
    } else {
        Some("bo@s.whatsapp.net".to_string())
    };
    row.kind = if id % 5 == 0 {
        "image".to_string()
    } else {
        "text".to_string()
    };
    row.text = Some(format!("m{id}"));
    if id % 5 == 0 {
        row.media_name = Some(format!("f{id}.jpg"));
        row.media_size = Some(id * 10);
    }
    if id % 7 == 0 {
        row.reply_to = Some(id - 1);
    }
    row.deleted = id % 11 == 0;
    row
}

fn expected_message(row: &MsgRow, chat_name: &str) -> Message {
    let sender = if row.outgoing {
        Sender::Me
    } else {
        let name = match row.sender_jid.as_deref() {
            Some("ana@s.whatsapp.net") => Some("Ana".to_string()),
            Some("bo@s.whatsapp.net") => Some("Bo".to_string()),
            _ => None,
        };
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
        chat_name: chat_name.to_string(),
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
    sender_slot: Option<usize>,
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
    chat_index: usize,
    filter: Filter,
}

fn ts_strategy() -> impl Strategy<Value = i64> {
    // Wide, but only instants `to_iso` can render. Historical local offsets
    // with a nonzero seconds field are not a message-query failure.
    prop_oneof![
        5 => -2_000_000_000i64..4_000_000_000,
        2 => 0i64..48,
    ]
    .prop_filter("renderable instant", |ts| to_iso(*ts).is_ok())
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
        "[a-z]{1,8}",
    ]
}

fn text_strategy() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        2 => Just(None),
        1 => Just(Some(String::new())),
        3 => "[ -~]{0,30}".prop_map(Some),
        1 => Just(Some("%_\\".to_string())),
        1 => Just(Some("reunión".to_string())),
    ]
}

fn bound_strategy() -> impl Strategy<Value = Option<i64>> {
    prop_oneof![
        3 => Just(None),
        2 => (-62_000_000_000i64..253_000_000_000).prop_map(Some),
        1 => (0i64..48).prop_map(Some),
    ]
}

fn chats_strategy() -> impl Strategy<Value = Vec<ChatRow>> {
    (
        -1_000_000_000i64..1_000_000_000,
        proptest::collection::vec(
            prop_oneof![
                1 => Just(String::new()),
                5 => "[ -~]{1,16}",
                1 => Just("é".to_string()),
            ],
            1..4,
        ),
    )
        .prop_map(|(first, names)| {
            names
                .into_iter()
                .enumerate()
                .map(|(index, name)| ChatRow {
                    id: first + i64::try_from(index).expect("chat count"),
                    name,
                })
                .collect()
        })
}

fn people_strategy() -> impl Strategy<Value = Vec<PersonRow>> {
    (
        0i64..1_000_000_000,
        proptest::collection::vec(
            prop_oneof![
                2 => Just(None),
                1 => Just(Some(String::new())),
                4 => "[A-Za-z0-9]{1,12}".prop_map(Some),
                1 => Just(Some("me".to_string())),
                1 => Just(Some("%".to_string())),
                1 => Just(Some("_".to_string())),
                1 => Just(Some("Ana".to_string())),
                1 => Just(Some("ana".to_string())),
            ],
            0..6,
        ),
    )
        .prop_map(|(base, names)| {
            names
                .into_iter()
                .enumerate()
                .map(|(index, name)| PersonRow {
                    jid: format!(
                        "{}@s.whatsapp.net",
                        base + i64::try_from(index).expect("person count")
                    ),
                    name,
                })
                .collect()
        })
}

fn draft_strategy(chat_count: usize, person_count: usize) -> BoxedStrategy<Draft> {
    let sender = if person_count == 0 {
        Just(None).boxed()
    } else {
        prop_oneof![
            1 => Just(None),
            2 => (0..person_count).prop_map(Some),
        ]
        .boxed()
    };
    (
        0..chat_count,
        ts_strategy(),
        any::<bool>(),
        sender,
        kind_strategy(),
        text_strategy(),
        prop_oneof![Just(None), "[ -~]{1,12}".prop_map(Some)],
        prop_oneof![
            2 => Just(None),
            1 => Just(Some(0i64)),
            1 => (-1_000i64..1_000_000).prop_map(Some),
        ],
        prop_oneof![
            2 => Just(None),
            1 => (-1_000_000_000i64..1_000_000_000).prop_map(Some),
        ],
        any::<bool>(),
    )
        .prop_map(
            |(
                chat_slot,
                ts,
                outgoing,
                sender_slot,
                kind,
                text,
                media_name,
                media_size,
                reply_to,
                deleted,
            )| Draft {
                chat_slot,
                ts,
                outgoing,
                sender_slot,
                kind,
                text,
                media_name,
                media_size,
                reply_to,
                deleted,
            },
        )
        .boxed()
}

fn sender_filter(people: Vec<PersonRow>) -> impl Strategy<Value = Option<SenderFilter>> {
    let by_jid = people.clone();
    let by_name = people;
    prop_oneof![
        3 => Just(None),
        2 => Just(Some(SenderFilter::Me)),
        2 => (0i64..1_000_000).prop_map(|n| Some(SenderFilter::Jid(format!("{n}@g.us")))),
        2 => "[A-Za-z0-9]{0,10}".prop_map(|name| Some(SenderFilter::Name(name))),
        1 => Just(Some(SenderFilter::Jid("%_%@s.whatsapp.net".to_string()))),
        1 => Just(Some(SenderFilter::Name("%".to_string()))),
        1 => Just(Some(SenderFilter::Name("_".to_string()))),
        3 => (0usize..8).prop_map(move |slot| {
            if by_jid.is_empty() {
                Some(SenderFilter::Me)
            } else {
                let person = &by_jid[slot % by_jid.len()];
                Some(SenderFilter::Jid(person.jid.clone()))
            }
        }),
        3 => (0usize..8).prop_map(move |slot| {
            if by_name.is_empty() {
                None
            } else {
                let person = &by_name[slot % by_name.len()];
                person.name.clone().map(SenderFilter::Name)
            }
        }),
    ]
}

fn scenarios() -> impl Strategy<Value = Scenario> {
    (
        chats_strategy(),
        people_strategy(),
        -1_000_000_000i64..1_000_000_000,
    )
        .prop_flat_map(|(chats, people, id_base)| {
            let chat_count = chats.len();
            let person_count = people.len();
            let people_for_filter = people.clone();
            (
                Just(chats),
                Just(people),
                proptest::collection::vec(draft_strategy(chat_count, person_count), 0..14),
                Just(id_base),
                0..chat_count,
                bound_strategy(),
                bound_strategy(),
                sender_filter(people_for_filter),
                prop_oneof![
                    Just(None),
                    Just(Some(Direction::In)),
                    Just(Some(Direction::Out)),
                ],
                prop_oneof![Just(Order::Asc), Just(Order::Desc)],
                1u32..6,
            )
        })
        .prop_map(
            |(
                chats,
                people,
                drafts,
                id_base,
                chat_index,
                after,
                before,
                sender,
                direction,
                order,
                limit,
            )| {
                let messages = drafts
                    .into_iter()
                    .enumerate()
                    .map(|(index, draft)| MsgRow {
                        id: id_base + i64::try_from(index).expect("message count"),
                        chat_id: chats[draft.chat_slot].id,
                        ts: draft.ts,
                        sender_jid: draft
                            .sender_slot
                            .and_then(|slot| people.get(slot).map(|person| person.jid.clone())),
                        outgoing: draft.outgoing,
                        kind: draft.kind,
                        text: draft.text,
                        media_name: draft.media_name,
                        media_size: draft.media_size,
                        reply_to: draft.reply_to,
                        deleted: draft.deleted,
                    })
                    .collect();
                Scenario {
                    chats,
                    people,
                    messages,
                    chat_index,
                    filter: Filter {
                        after,
                        before,
                        sender,
                        direction,
                        order,
                        limit: Some(limit),
                        cursor: None,
                    },
                }
            },
        )
}

fn keeps(row: &MsgRow, chat_id: i64, people: &[PersonRow], filter: &Filter) -> bool {
    if row.chat_id != chat_id {
        return false;
    }
    if let Some(after) = filter.after
        && row.ts < after
    {
        return false;
    }
    if let Some(before) = filter.before
        && row.ts >= before
    {
        return false;
    }
    if let Some(sender) = &filter.sender
        && !sender_matches(row, people, sender)
    {
        return false;
    }
    if let Some(direction) = filter.direction
        && !direction_matches(row, direction)
    {
        return false;
    }
    true
}

fn sender_matches(row: &MsgRow, people: &[PersonRow], sender: &SenderFilter) -> bool {
    match sender {
        SenderFilter::Me => row.outgoing,
        SenderFilter::Jid(jid) => row.sender_jid.as_ref() == Some(jid),
        SenderFilter::Name(name) => {
            let folded = name.to_lowercase();
            row.sender_jid
                .as_ref()
                .and_then(|jid| people.iter().find(|person| &person.jid == jid))
                .and_then(|person| person.name.as_ref())
                .is_some_and(|stored| stored.to_lowercase() == folded)
        }
    }
}

fn direction_matches(row: &MsgRow, direction: Direction) -> bool {
    match direction {
        Direction::In => !row.outgoing,
        Direction::Out => row.outgoing,
    }
}

fn spec_order(order: Order, left: &MsgRow, right: &MsgRow) -> Ordering {
    let chronological = left.ts.cmp(&right.ts).then(left.id.cmp(&right.id));
    match order {
        Order::Asc => chronological,
        Order::Desc => chronological.reverse(),
    }
}

fn spec_rows(scenario: &Scenario) -> Vec<MsgRow> {
    let chat_id = scenario.chats[scenario.chat_index].id;
    let mut kept: Vec<MsgRow> = scenario
        .messages
        .iter()
        .filter(|row| keeps(row, chat_id, &scenario.people, &scenario.filter))
        .cloned()
        .collect();
    kept.sort_by(|left, right| spec_order(scenario.filter.order, left, right));
    kept
}

fn expected_sender(row: &MsgRow, people: &[PersonRow]) -> Sender {
    if row.outgoing {
        return Sender::Me;
    }
    let name = row
        .sender_jid
        .as_ref()
        .and_then(|jid| people.iter().find(|person| &person.jid == jid))
        .and_then(|person| person.name.clone());
    Sender::Other {
        name,
        jid: row.sender_jid.clone().unwrap_or_default(),
    }
}

fn expected_media(row: &MsgRow) -> Option<Media> {
    match (&row.media_name, row.media_size) {
        (None, None) => None,
        (name, size) => Some(Media {
            name: name.clone(),
            size,
        }),
    }
}

fn same(message: &Message, row: &MsgRow, chat: &ChatRow, people: &[PersonRow]) {
    assert_eq!(message.id, row.id);
    assert_eq!(message.chat_id, chat.id);
    assert_eq!(message.chat_name, chat.name);
    assert_offset_iso(row.ts, &message.ts);
    assert_eq!(message.sender, expected_sender(row, people));
    assert_eq!(
        message.direction,
        if row.outgoing {
            Direction::Out
        } else {
            Direction::In
        }
    );
    assert_eq!(message.kind, row.kind);
    assert_eq!(message.text, row.text);
    assert_eq!(message.media, expected_media(row));
    assert_eq!(message.reply_to, row.reply_to);
    assert_eq!(message.deleted, row.deleted);
}

fn assert_pages_match(conn: &Connection, scenario: &Scenario, expected: &[MsgRow]) {
    let chat = &scenario.chats[scenario.chat_index];
    let chat_ref = ChatRef::Id(chat.id);
    let limit = scenario.filter.limit.expect("page size") as usize;
    let mut cursor = None;
    let mut offset = 0;
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps <= expected.len() + 1, "paging did not end");
        let page = list(
            conn,
            &chat_ref,
            &Filter {
                cursor,
                ..scenario.filter.clone()
            },
        )
        .expect("page");
        if offset == expected.len() {
            assert!(page.messages.is_empty());
            assert!(page.next.is_none());
            return;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(page.messages.len(), end - offset);
        for (message, row) in page.messages.iter().zip(&expected[offset..end]) {
            same(message, row, chat, &scenario.people);
        }
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none());
            return;
        }
        let next = page.next.expect("cursor");
        assert_eq!(next.order, scenario.filter.order);
        assert_eq!(next.id, expected[offset - 1].id);
        assert_eq!(next.ts, expected[offset - 1].ts);
        cursor = Some(next);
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
    fn pages_match_an_independent_order(scenario in scenarios()) {
        let (_dir, conn) = open_index();
        insert_scenario(&conn, &scenario);
        let expected = spec_rows(&scenario);
        assert_pages_match(&conn, &scenario, &expected);
        if expected.len() >= 2 {
            let chat = &scenario.chats[scenario.chat_index];
            let anchor = &expected[expected.len() / 2 - 1];
            let page = list(
                &conn,
                &ChatRef::Id(chat.id),
                &Filter {
                    cursor: Some(Key {
                        order: scenario.filter.order,
                        ts: anchor.ts,
                        id: anchor.id,
                    }),
                    limit: Some(200),
                    ..scenario.filter.clone()
                },
            )
            .expect("suffix");
            let rest = &expected[expected.len() / 2..];
            assert_eq!(page.messages.len(), rest.len());
            for (message, row) in page.messages.iter().zip(rest) {
                same(message, row, chat, &scenario.people);
            }
            assert!(page.next.is_none());
        }
    }
}
