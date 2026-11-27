//! `list_chats` over the index (FR-016, FR-024).
//!
//! Expected orders below are written out as ids. The property test compares
//! pages with a separate Rust ordering, not with the SQL under test.

use std::cmp::Ordering;

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::chats::{Chat, Error, Filter, Key, Kind, Sort, list};

fn open_index() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_writer(&dir.path().join("index.db")).expect("index");
    (dir, conn)
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Direct => "direct",
        Kind::Group => "group",
        Kind::Broadcast => "broadcast",
    }
}

#[derive(Clone, Debug)]
struct Row {
    id: i64,
    name: String,
    kind: Kind,
    archived: bool,
    last_msg_ts: Option<i64>,
    msg_count: i64,
}

fn insert(conn: &Connection, row: &Row) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind, archived, last_msg_ts, msg_count) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        (
            row.id,
            format!("{}@s.whatsapp.net", row.id),
            row.name.as_str(),
            kind_label(row.kind),
            i64::from(row.archived),
            row.last_msg_ts,
            row.msg_count,
        ),
    )
    .expect("insert chat");
}

fn sample(conn: &Connection) {
    let rows = [
        Row {
            id: 10,
            name: "b".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(100),
            msg_count: 1,
        },
        Row {
            id: 3,
            name: "A".into(),
            kind: Kind::Group,
            archived: false,
            last_msg_ts: Some(100),
            msg_count: 5,
        },
        Row {
            id: 7,
            name: "A".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(50),
            msg_count: 5,
        },
        Row {
            id: 2,
            name: "é".into(),
            kind: Kind::Broadcast,
            archived: false,
            last_msg_ts: None,
            msg_count: 0,
        },
        Row {
            id: 8,
            name: "Z".into(),
            kind: Kind::Direct,
            archived: true,
            last_msg_ts: Some(999),
            msg_count: 100,
        },
        Row {
            id: 4,
            name: "a".into(),
            kind: Kind::Group,
            archived: false,
            last_msg_ts: Some(-5),
            msg_count: 5,
        },
    ];
    for row in &rows {
        insert(conn, row);
    }
}

fn chat(
    id: i64,
    name: &str,
    kind: Kind,
    last_msg_ts: Option<i64>,
    msg_count: i64,
    archived: bool,
) -> Chat {
    Chat {
        id,
        name: name.to_string(),
        kind,
        last_msg_ts,
        msg_count,
        archived,
    }
}

fn filter_with(sort: Sort, limit: u32) -> Filter {
    Filter {
        sort,
        limit: Some(limit),
        ..Filter::default()
    }
}

fn ids_of(page_chats: &[Chat]) -> Vec<i64> {
    page_chats.iter().map(|chat| chat.id).collect()
}

/// Page with `filter.limit` until the cursor ends. `expected` is the full id order.
fn assert_paged_ids(conn: &Connection, base: &Filter, expected: &[i64]) {
    let limit = base.limit.expect("page size") as usize;
    assert!(limit > 0, "this helper walks a positive page size");
    let mut after = None;
    let mut offset = 0;
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps <= expected.len() + 1, "paging did not end");
        let page = list(
            conn,
            &Filter {
                after: after.clone(),
                ..base.clone()
            },
        )
        .expect("page");
        if offset == expected.len() {
            assert!(page.chats.is_empty());
            assert!(page.next.is_none());
            break;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(ids_of(&page.chats), expected[offset..end]);
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none());
            break;
        }
        let next = page.next.expect("cursor when rows remain");
        assert_eq!(key_id(&next), expected[offset - 1]);
        after = Some(next);
    }
}

fn key_id(key: &Key) -> i64 {
    match key {
        Key::LastMessage { id, .. } | Key::Name { id, .. } | Key::Count { id, .. } => *id,
    }
}

#[test]
fn empty_index_returns_no_chats() {
    let (_dir, conn) = open_index();
    let page = list(&conn, &Filter::default()).expect("page");
    assert!(page.chats.is_empty());
    assert!(page.next.is_none());
}

#[test]
fn default_list_is_newest_message_without_archived() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let page = list(&conn, &filter_with(Sort::LastMessage, 50)).expect("page");
    assert!(page.next.is_none());
    assert_eq!(
        page.chats,
        vec![
            chat(3, "A", Kind::Group, Some(100), 5, false),
            chat(10, "b", Kind::Direct, Some(100), 1, false),
            chat(7, "A", Kind::Direct, Some(50), 5, false),
            chat(4, "a", Kind::Group, Some(-5), 5, false),
            chat(2, "é", Kind::Broadcast, None, 0, false),
        ]
    );
}

#[test]
fn include_archived_keeps_the_flag_and_sorts_it_by_recency() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let page = list(
        &conn,
        &Filter {
            include_archived: true,
            limit: Some(50),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&page.chats), [8, 3, 10, 7, 4, 2]);
    assert!(page.chats[0].archived);
    assert_eq!(page.chats[0].last_msg_ts, Some(999));
}

#[test]
fn name_sort_is_byte_order_then_smaller_id() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let page = list(&conn, &filter_with(Sort::Name, 50)).expect("page");
    // 'A' < 'a' < 'b' < 'é'; the two "A" rows break the tie by id.
    assert_eq!(ids_of(&page.chats), [3, 7, 4, 10, 2]);
    let with_archived = list(
        &conn,
        &Filter {
            sort: Sort::Name,
            include_archived: true,
            limit: Some(50),
            ..Filter::default()
        },
    )
    .expect("page");
    // 'Z' sits between 'A' and 'a' in byte order.
    assert_eq!(ids_of(&with_archived.chats), [3, 7, 8, 4, 10, 2]);
}

#[test]
fn count_sort_is_highest_first_then_smaller_id() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let page = list(&conn, &filter_with(Sort::Count, 50)).expect("page");
    assert_eq!(ids_of(&page.chats), [3, 4, 7, 10, 2]);
    assert_eq!(
        page.chats
            .iter()
            .map(|chat| chat.msg_count)
            .collect::<Vec<_>>(),
        [5, 5, 5, 1, 0]
    );
}

#[test]
fn each_sort_returns_every_chat_once_across_pages() {
    let (_dir, conn) = open_index();
    sample(&conn);

    // Limit 1 crosses the shared timestamp 100 (ids 3 then 10). Limit 3 is the
    // same order with the boundary on a different key.
    assert_paged_ids(&conn, &filter_with(Sort::LastMessage, 1), &[3, 10, 7, 4, 2]);
    assert_paged_ids(&conn, &filter_with(Sort::LastMessage, 3), &[3, 10, 7, 4, 2]);
    assert_paged_ids(&conn, &filter_with(Sort::LastMessage, 2), &[3, 10, 7, 4, 2]);
    let first = list(&conn, &filter_with(Sort::LastMessage, 2)).expect("page");
    assert_eq!(
        first.next,
        Some(Key::LastMessage {
            ts: Some(100),
            id: 10
        })
    );
    let after_last_timestamp = list(
        &conn,
        &Filter {
            limit: Some(10),
            after: Some(Key::LastMessage {
                ts: Some(-5),
                id: 4,
            }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&after_last_timestamp.chats), [2]);
    assert_eq!(after_last_timestamp.chats[0].last_msg_ts, None);
    assert!(after_last_timestamp.next.is_none());
    let inside_nulls = list(
        &conn,
        &Filter {
            limit: Some(10),
            after: Some(Key::LastMessage { ts: None, id: 1 }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&inside_nulls.chats), [2]);
    let after_null = list(
        &conn,
        &Filter {
            limit: Some(10),
            after: Some(Key::LastMessage { ts: None, id: 2 }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert!(after_null.chats.is_empty());
    assert!(after_null.next.is_none());

    assert_paged_ids(&conn, &filter_with(Sort::Name, 1), &[3, 7, 4, 10, 2]);
    let name_tie = list(&conn, &filter_with(Sort::Name, 1)).expect("page");
    assert_eq!(
        name_tie.next,
        Some(Key::Name {
            name: "A".into(),
            id: 3
        })
    );
    let after_name_tie = list(
        &conn,
        &Filter {
            sort: Sort::Name,
            limit: Some(10),
            after: Some(Key::Name {
                name: "A".into(),
                id: 3,
            }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&after_name_tie.chats), [7, 4, 10, 2]);

    assert_paged_ids(&conn, &filter_with(Sort::Count, 1), &[3, 4, 7, 10, 2]);
    let after_count_tie = list(
        &conn,
        &Filter {
            sort: Sort::Count,
            limit: Some(10),
            after: Some(Key::Count { count: 5, id: 3 }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&after_count_tie.chats), [4, 7, 10, 2]);

    // A full last page must not invent another cursor.
    assert_paged_ids(&conn, &filter_with(Sort::LastMessage, 5), &[3, 10, 7, 4, 2]);

    // Two further chats with no message, so limit 1 steps inside that group.
    insert(
        &conn,
        &Row {
            id: 1,
            name: "late".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: None,
            msg_count: 0,
        },
    );
    insert(
        &conn,
        &Row {
            id: 6,
            name: "later".into(),
            kind: Kind::Group,
            archived: false,
            last_msg_ts: None,
            msg_count: 0,
        },
    );
    assert_paged_ids(
        &conn,
        &filter_with(Sort::LastMessage, 1),
        &[3, 10, 7, 4, 1, 2, 6],
    );
}

#[test]
fn name_substring_is_literal_and_ascii_case_insensitive() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let named = |needle: &str| {
        list(
            &conn,
            &Filter {
                name_substring: Some(needle.to_string()),
                limit: Some(50),
                ..Filter::default()
            },
        )
        .expect("page")
    };
    assert_eq!(ids_of(&named("a").chats), [3, 7, 4]);
    assert_eq!(ids_of(&named("B").chats), [10]);
    assert_eq!(ids_of(&named("b").chats), [10]);
    assert!(named("e").chats.is_empty());
    assert!(named("É").chats.is_empty());
    assert_eq!(ids_of(&named("é").chats), [2]);
    assert!(named("whatsapp").chats.is_empty());
    assert_eq!(ids_of(&named("").chats), [3, 10, 7, 4, 2]);

    let (_dir, conn) = open_index();
    insert(
        &conn,
        &Row {
            id: 1,
            name: "100%".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(2),
            msg_count: 1,
        },
    );
    insert(
        &conn,
        &Row {
            id: 2,
            name: "100".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(1),
            msg_count: 1,
        },
    );
    insert(
        &conn,
        &Row {
            id: 3,
            name: "a_b".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(3),
            msg_count: 1,
        },
    );
    insert(
        &conn,
        &Row {
            id: 4,
            name: "ab".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(4),
            msg_count: 1,
        },
    );
    insert(
        &conn,
        &Row {
            id: 5,
            name: "a\\b".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(6),
            msg_count: 1,
        },
    );
    insert(
        &conn,
        &Row {
            id: 7,
            name: "MiXeD".into(),
            kind: Kind::Direct,
            archived: false,
            last_msg_ts: Some(8),
            msg_count: 1,
        },
    );
    let wild = |needle: &str| {
        list(
            &conn,
            &Filter {
                name_substring: Some(needle.to_string()),
                limit: Some(50),
                ..Filter::default()
            },
        )
        .expect("page")
    };
    assert_eq!(ids_of(&wild("%").chats), [1]);
    assert_eq!(ids_of(&wild("_").chats), [3]);
    assert_eq!(ids_of(&wild("\\").chats), [5]);
    assert_eq!(ids_of(&wild("ixE").chats), [7]);
    assert_eq!(ids_of(&wild("00").chats), [1, 2]);
}

#[test]
fn kind_and_active_since_filter() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let selected = |kind: Option<Kind>, since: Option<i64>, archived: bool| {
        list(
            &conn,
            &Filter {
                kind,
                active_since: since,
                include_archived: archived,
                limit: Some(50),
                ..Filter::default()
            },
        )
        .expect("page")
    };
    assert_eq!(
        ids_of(&selected(Some(Kind::Direct), None, false).chats),
        [10, 7]
    );
    assert_eq!(
        ids_of(&selected(Some(Kind::Group), None, false).chats),
        [3, 4]
    );
    assert_eq!(
        ids_of(&selected(Some(Kind::Broadcast), None, false).chats),
        [2]
    );
    assert_eq!(ids_of(&selected(None, Some(100), false).chats), [3, 10]);
    assert_eq!(ids_of(&selected(None, Some(50), false).chats), [3, 10, 7]);
    assert_eq!(
        ids_of(&selected(None, Some(-5), false).chats),
        [3, 10, 7, 4]
    );
    assert!(selected(None, Some(101), false).chats.is_empty());
    assert!(selected(None, Some(1000), true).chats.is_empty());
    assert_eq!(ids_of(&selected(None, Some(999), true).chats), [8]);
    assert_eq!(
        ids_of(&selected(Some(Kind::Group), Some(0), false).chats),
        [3]
    );
}

#[test]
fn filters_combine_with_a_name_substring() {
    let (_dir, conn) = open_index();
    sample(&conn);
    let page = list(
        &conn,
        &Filter {
            name_substring: Some("A".into()),
            kind: Some(Kind::Group),
            active_since: Some(0),
            limit: Some(50),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&page.chats), [3]);
    assert!(!page.chats[0].archived);
}

#[test]
fn omitted_limit_is_fifty_and_larger_requests_stop_at_two_hundred() {
    let (_dir, conn) = open_index();
    insert(
        &conn,
        &Row {
            id: 1000,
            name: "hidden".into(),
            kind: Kind::Direct,
            archived: true,
            last_msg_ts: Some(i64::MAX),
            msg_count: 1,
        },
    );
    for id in 1..=60 {
        insert(
            &conn,
            &Row {
                id,
                name: format!("c{id}"),
                kind: Kind::Direct,
                archived: false,
                last_msg_ts: Some(id),
                msg_count: id,
            },
        );
    }
    let page = list(&conn, &Filter::default()).expect("page");
    assert_eq!(page.chats.len(), 50);
    assert_eq!(page.chats[0].id, 60);
    assert_eq!(page.chats[49].id, 11);
    assert!(page.chats.iter().all(|chat| !chat.archived));
    assert_eq!(
        page.next,
        Some(Key::LastMessage {
            ts: Some(11),
            id: 11
        })
    );
    let rest = list(
        &conn,
        &Filter {
            after: page.next,
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ids_of(&rest.chats), (1..=10).rev().collect::<Vec<_>>());
    assert!(rest.next.is_none());

    let ten = list(
        &conn,
        &Filter {
            limit: Some(10),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(ten.chats.len(), 10);
    assert_eq!(ten.chats[0].id, 60);

    let none = list(
        &conn,
        &Filter {
            limit: Some(0),
            ..Filter::default()
        },
    )
    .expect("page");
    assert!(none.chats.is_empty());
    assert!(none.next.is_none());

    let (_dir, conn) = open_index();
    for id in 1..=200 {
        insert(
            &conn,
            &Row {
                id,
                name: format!("n{id}"),
                kind: Kind::Group,
                archived: false,
                last_msg_ts: Some(id),
                msg_count: 0,
            },
        );
    }
    let exact = list(
        &conn,
        &Filter {
            limit: Some(200),
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(exact.chats.len(), 200);
    assert!(exact.next.is_none());

    insert(
        &conn,
        &Row {
            id: 201,
            name: "n201".into(),
            kind: Kind::Group,
            archived: false,
            last_msg_ts: Some(201),
            msg_count: 0,
        },
    );
    for limit in [201, 10_000, u32::MAX] {
        let capped = list(
            &conn,
            &Filter {
                limit: Some(limit),
                ..Filter::default()
            },
        )
        .expect("page");
        assert_eq!(capped.chats.len(), 200, "limit {limit}");
        assert_eq!(capped.chats[0].id, 201);
        assert_eq!(capped.chats[199].id, 2);
        assert_eq!(capped.next, Some(Key::LastMessage { ts: Some(2), id: 2 }));
    }
}

#[test]
fn cursor_for_another_sort_is_rejected() {
    let (_dir, conn) = open_index();
    let mismatches = [
        Filter {
            sort: Sort::Name,
            after: Some(Key::Count { count: 1, id: 1 }),
            ..Filter::default()
        },
        Filter {
            sort: Sort::Count,
            after: Some(Key::Name {
                name: "A".into(),
                id: 1,
            }),
            ..Filter::default()
        },
        Filter {
            sort: Sort::LastMessage,
            after: Some(Key::Name {
                name: "A".into(),
                id: 1,
            }),
            ..Filter::default()
        },
    ];
    for filter in mismatches {
        let err = list(&conn, &filter).expect_err("mismatched cursor");
        assert!(matches!(err, Error::Cursor));
    }
}

/// Specification of FR-016 used only by the property test.
fn keeps(row: &Row, filter: &Filter) -> bool {
    if !filter.include_archived && row.archived {
        return false;
    }
    if let Some(kind) = filter.kind
        && row.kind != kind
    {
        return false;
    }
    if let Some(since) = filter.active_since {
        match row.last_msg_ts {
            Some(ts) if ts >= since => {}
            _ => return false,
        }
    }
    if let Some(needle) = &filter.name_substring
        && !needle.is_empty()
        && !row
            .name
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    {
        return false;
    }
    true
}

fn spec_order(sort: Sort, left: &Row, right: &Row) -> Ordering {
    let primary = match sort {
        Sort::LastMessage => match (left.last_msg_ts, right.last_msg_ts) {
            (Some(newer), Some(older)) => older.cmp(&newer),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        Sort::Name => left.name.as_bytes().cmp(right.name.as_bytes()),
        Sort::Count => right.msg_count.cmp(&left.msg_count),
    };
    primary.then(left.id.cmp(&right.id))
}

fn spec_rows(rows: &[Row], filter: &Filter) -> Vec<Row> {
    let mut kept: Vec<Row> = rows
        .iter()
        .filter(|row| keeps(row, filter))
        .cloned()
        .collect();
    kept.sort_by(|left, right| spec_order(filter.sort, left, right));
    kept
}

fn same(chat: &Chat, row: &Row) {
    assert_eq!(chat.id, row.id);
    assert_eq!(chat.name, row.name);
    assert_eq!(chat.kind, row.kind);
    assert_eq!(chat.last_msg_ts, row.last_msg_ts);
    assert_eq!(chat.msg_count, row.msg_count);
    assert_eq!(chat.archived, row.archived);
}

fn assert_pages_match(conn: &Connection, filter: &Filter, expected: &[Row]) {
    let limit = filter.limit.expect("page size") as usize;
    let mut after = None;
    let mut offset = 0;
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps <= expected.len() + 1, "paging did not end");
        let page = list(
            conn,
            &Filter {
                after: after.clone(),
                ..filter.clone()
            },
        )
        .expect("page");
        if offset == expected.len() {
            assert!(page.chats.is_empty());
            assert!(page.next.is_none());
            return;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(page.chats.len(), end - offset);
        for (chat, row) in page.chats.iter().zip(&expected[offset..end]) {
            same(chat, row);
        }
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none());
            return;
        }
        after = Some(page.next.expect("cursor"));
    }
}

fn name_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("%".to_string()),
        Just("_".to_string()),
        Just("%_%".to_string()),
        Just("a".to_string()),
        Just("A".to_string()),
        Just("é".to_string()),
        Just("🎉".to_string()),
        "[ -~]{0,12}",
    ]
}

fn ts_strategy() -> impl Strategy<Value = Option<i64>> {
    prop_oneof![
        3 => Just(None),
        1 => Just(Some(0)),
        1 => Just(Some(-1)),
        1 => Just(Some(1_700_000_000)),
        4 => (-1_000_000_000i64..1_000_000_000).prop_map(Some),
    ]
}

fn count_strategy() -> impl Strategy<Value = i64> {
    prop_oneof![
        1 => Just(0),
        1 => Just(1),
        1 => Just(-1),
        4 => -1_000_000i64..1_000_000,
    ]
}

fn chat_rows() -> impl Strategy<Value = Vec<Row>> {
    (
        -1_000_000_000i64..1_000_000_000,
        proptest::collection::vec(
            (
                name_strategy(),
                prop_oneof![Just(Kind::Direct), Just(Kind::Group), Just(Kind::Broadcast),],
                any::<bool>(),
                ts_strategy(),
                count_strategy(),
            ),
            0..18,
        ),
    )
        .prop_map(|(first_id, fields)| {
            fields
                .into_iter()
                .enumerate()
                .map(
                    |(index, (name, kind, archived, last_msg_ts, msg_count))| Row {
                        id: first_id + i64::try_from(index).expect("row count fits"),
                        name,
                        kind,
                        archived,
                        last_msg_ts,
                        msg_count,
                    },
                )
                .collect()
        })
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn pages_match_an_independent_order(
        rows in chat_rows(),
        needle in prop_oneof![
            Just(None),
            Just(Some(String::new())),
            Just(Some("%".to_string())),
            Just(Some("_".to_string())),
            Just(Some("a".to_string())),
            Just(Some("é".to_string())),
            "[ -~]{0,3}".prop_map(Some),
        ],
        kind in prop_oneof![
            Just(None),
            Just(Some(Kind::Direct)),
            Just(Some(Kind::Group)),
            Just(Some(Kind::Broadcast)),
        ],
        since in prop_oneof![
            Just(None),
            Just(Some(0i64)),
            (-1_000_000_000i64..1_000_000_000).prop_map(Some),
        ],
        include_archived in any::<bool>(),
        sort in prop_oneof![Just(Sort::LastMessage), Just(Sort::Name), Just(Sort::Count)],
        limit in 1u32..6,
    ) {
        let (_dir, conn) = open_index();
        for row in &rows {
            insert(&conn, row);
        }
        let filter = Filter {
            name_substring: needle,
            kind,
            active_since: since,
            include_archived,
            sort,
            limit: Some(limit),
            after: None,
        };
        let expected = spec_rows(&rows, &filter);
        assert_pages_match(&conn, &filter, &expected);
        if expected.len() >= 2 {
            let anchor = &expected[expected.len() / 2 - 1];
            let after = match sort {
                Sort::LastMessage => Key::LastMessage {
                    ts: anchor.last_msg_ts,
                    id: anchor.id,
                },
                Sort::Name => Key::Name {
                    name: anchor.name.clone(),
                    id: anchor.id,
                },
                Sort::Count => Key::Count {
                    count: anchor.msg_count,
                    id: anchor.id,
                },
            };
            let page = list(
                &conn,
                &Filter {
                    after: Some(after),
                    limit: Some(200),
                    ..filter.clone()
                },
            )
            .expect("suffix");
            let rest = &expected[expected.len() / 2..];
            assert_eq!(page.chats.len(), rest.len());
            for (chat, row) in page.chats.iter().zip(rest) {
                same(chat, row);
            }
            assert!(page.next.is_none());
        }
    }
}
