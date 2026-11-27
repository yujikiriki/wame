//! Message search over the index (FR-018, FR-023, FR-024).
//!
//! Match membership for the property test is "the whitespace-separated word
//! `alpha`", compared with FTS5's own `bm25` only when checking rank order.
//! That ordering is computed here, not taken from [`search`].

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::fts_query;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::search::{
    ChatFilter, Direction, Error, Filter, Hit, Key, Rank, Sender, search,
};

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
        "INSERT INTO person (jid, name, is_me) VALUES (?1, ?2, 0)",
        (jid, name),
    )
    .expect("insert person");
}

struct Msg {
    id: i64,
    chat_id: i64,
    ts: i64,
    sender_jid: Option<String>,
    outgoing: bool,
    kind: &'static str,
    text: Option<&'static str>,
    media_name: Option<&'static str>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    deleted: bool,
}

fn insert_message(conn: &Connection, msg: &Msg) {
    conn.execute(
        "INSERT INTO message (
            id, chat_id, ts, sender_jid, outgoing, kind, text,
            media_name, media_size, reply_to, deleted
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        (
            msg.id,
            msg.chat_id,
            msg.ts,
            msg.sender_jid.as_deref(),
            i64::from(msg.outgoing),
            msg.kind,
            msg.text,
            msg.media_name,
            msg.media_size,
            msg.reply_to,
            i64::from(msg.deleted),
        ),
    )
    .expect("insert message");
}

fn text_at(id: i64, chat_id: i64, ts: i64, text: &'static str) -> Msg {
    Msg {
        id,
        chat_id,
        ts,
        sender_jid: None,
        outgoing: false,
        kind: "text",
        text: Some(text),
        media_name: None,
        media_size: None,
        reply_to: None,
        deleted: false,
    }
}

fn searching(query: &str) -> Filter {
    Filter {
        query: query.to_string(),
        limit: Some(50),
        ..Filter::default()
    }
}

fn ids_of(hits: &[Hit]) -> Vec<i64> {
    hits.iter().map(|hit| hit.id).collect()
}

fn key_id(key: &Key) -> i64 {
    match key {
        Key::Relevance { id, .. } | Key::Date { id, .. } => *id,
    }
}

fn chat_message(err: Error) -> String {
    match err {
        Error::Chat(inner) => inner.to_string(),
        other => panic!("expected a chat error, got {other}"),
    }
}

/// Page with `filter.limit` until the cursor ends. `expected` is the full id order.
fn assert_paged(conn: &Connection, base: &Filter, expected: &[i64]) {
    let limit = base.limit.expect("page size") as usize;
    assert!(limit > 0, "this helper walks a positive page size");
    let mut cursor = None;
    let mut offset = 0;
    for step in 1..=expected.len() + 1 {
        let page = search(
            conn,
            &Filter {
                cursor: cursor.clone(),
                ..base.clone()
            },
        )
        .expect("page");
        if offset == expected.len() {
            assert!(page.hits.is_empty(), "extra page at step {step}");
            assert!(page.next.is_none());
            return;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(ids_of(&page.hits), expected[offset..end], "step {step}");
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none(), "cursor after the last hit");
            return;
        }
        let next = page.next.expect("cursor when rows remain");
        assert_eq!(key_id(&next), expected[offset - 1]);
        cursor = Some(next);
    }
    panic!("paging did not end");
}

fn bm25(conn: &Connection, query: &str, id: i64) -> f64 {
    let expr = fts_query::expression(query);
    conn.query_row(
        "SELECT bm25(message_fts) FROM message_fts \
         WHERE message_fts MATCH ?1 AND rowid = ?2",
        (expr, id),
        |row| row.get(0),
    )
    .expect("bm25")
}

#[test]
fn reunion_matches_without_accents_and_marks_the_original_word() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &text_at(4, 1, 1_700_000_000, "La reunión es mañana"));
    insert_message(&conn, &text_at(5, 1, 1_700_000_100, "unrelated picnic"));

    for (query, marked) in [
        ("reunion", "[reunión]"),
        ("reunión", "[reunión]"),
        ("manana", "[mañana]"),
    ] {
        let page = search(&conn, &searching(query)).expect(query);
        assert_eq!(ids_of(&page.hits), [4], "{query}");
        assert_eq!(page.hits[0].chat_id, 1);
        assert_eq!(page.hits[0].chat_name, "Family");
        assert_eq!(page.hits[0].ts, 1_700_000_000);
        assert!(!page.hits[0].outgoing);
        assert_eq!(page.hits[0].text.as_deref(), Some("La reunión es mañana"));
        assert!(
            page.hits[0].snippet.contains(marked),
            "{query} snippet {}",
            page.hits[0].snippet
        );
        assert!(page.next.is_none());
    }
}

#[test]
fn quoted_phrase_matches_only_adjacent_tokens() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &text_at(1, 1, 30, "say hello world now"));
    insert_message(&conn, &text_at(2, 1, 20, "hello there world"));
    insert_message(&conn, &text_at(3, 1, 10, "reunión de mañana"));
    insert_message(&conn, &text_at(4, 1, 40, "la reunión mañana sigue"));

    let page = search(&conn, &searching("\"hello world\"")).expect("phrase");
    assert_eq!(ids_of(&page.hits), [1]);
    assert!(
        page.hits[0].snippet.contains("[hello world]"),
        "{}",
        page.hits[0].snippet
    );

    let folded = search(&conn, &searching("\"reunion manana\"")).expect("folded phrase");
    assert_eq!(ids_of(&folded.hits), [4]);
    assert!(
        folded.hits[0].snippet.contains("[reunión mañana]"),
        "{}",
        folded.hits[0].snippet
    );
    let spaced = search(&conn, &searching("\"reunión mañana\"")).expect("accented phrase");
    assert_eq!(ids_of(&spaced.hits), [4]);
}

#[test]
fn or_matches_either_term_and_and_is_a_word() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &text_at(1, 1, 4, "red AND blue"));
    insert_message(&conn, &text_at(2, 1, 3, "red blue"));
    insert_message(&conn, &text_at(3, 1, 2, "red"));
    insert_message(&conn, &text_at(4, 1, 1, "blue"));

    let either = search(&conn, &searching("red OR blue")).expect("or");
    let mut got = ids_of(&either.hits);
    got.sort();
    assert_eq!(got, [1, 2, 3, 4]);

    let literal = search(&conn, &searching("red AND blue")).expect("and");
    assert_eq!(ids_of(&literal.hits), [1]);

    let lower = search(&conn, &searching("red or blue")).expect("lower or");
    assert!(lower.hits.is_empty());
}

#[test]
fn trailing_star_is_a_prefix() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &text_at(1, 1, 5, "reunion"));
    insert_message(&conn, &text_at(2, 1, 4, "reunión"));
    insert_message(&conn, &text_at(3, 1, 3, "reun"));
    insert_message(&conn, &text_at(4, 1, 2, "real"));
    insert_message(&conn, &text_at(5, 1, 1, "mañana"));

    let prefixed = search(&conn, &searching("reun*")).expect("prefix");
    let mut got = ids_of(&prefixed.hits);
    got.sort();
    assert_eq!(got, [1, 2, 3]);

    let quoted = search(&conn, &searching("\"reun\"*")).expect("quoted prefix");
    let mut got = ids_of(&quoted.hits);
    got.sort();
    assert_eq!(got, [1, 2, 3]);

    let manana = search(&conn, &searching("manan*")).expect("accent prefix");
    assert_eq!(ids_of(&manana.hits), [5]);
    assert!(
        manana.hits[0].snippet.contains("[mañana]"),
        "{}",
        manana.hits[0].snippet
    );
}

#[test]
fn stray_punctuation_is_literal_and_never_a_syntax_error() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_message(&conn, &text_at(1, 1, 2, "La reunión es mañana"));
    insert_message(&conn, &text_at(2, 1, 1, "picnic"));

    for query in ["-reunion", "reunion.", "(reunion", "reunion)"] {
        let page = search(&conn, &searching(query)).unwrap_or_else(|err| panic!("{query}: {err}"));
        assert_eq!(ids_of(&page.hits), [1], "{query}");
    }

    for query in [
        "NOT reunion",
        "nosuch:reunion",
        "\"reunion",
        "***",
        "\"",
        "OR",
        ":",
        "",
    ] {
        let page = search(&conn, &searching(query)).unwrap_or_else(|err| panic!("{query}: {err}"));
        assert!(
            page.hits.iter().all(|hit| hit.id != 2),
            "{query} returned picnic"
        );
    }
    let excluded = search(&conn, &searching("NOT reunion")).expect("literal not");
    assert!(excluded.hits.is_empty());
    let column = search(&conn, &searching("nosuch:reunion")).expect("column");
    assert!(column.hits.is_empty());
}

#[test]
fn filters_combine_and_each_kept_hit_is_returned_once() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_chat(&conn, 2, "Work");
    insert_person(&conn, "ana@x", Some("Ana"));
    insert_person(&conn, "bob@x", Some("Bob"));

    let row = |id, chat, ts, sender: &str, outgoing, kind| Msg {
        id,
        chat_id: chat,
        ts,
        sender_jid: Some(sender.to_string()),
        outgoing,
        kind,
        text: Some("alpha lease"),
        media_name: None,
        media_size: None,
        reply_to: None,
        deleted: false,
    };
    insert_message(&conn, &row(1, 1, 100, "ana@x", false, "text"));
    insert_message(&conn, &row(2, 2, 100, "ana@x", false, "text"));
    insert_message(&conn, &row(3, 1, 100, "bob@x", false, "text"));
    insert_message(&conn, &row(4, 1, 99, "ana@x", false, "text"));
    insert_message(&conn, &row(5, 1, 100, "ana@x", true, "text"));
    insert_message(&conn, &row(6, 1, 200, "ana@x", false, "text"));
    insert_message(&conn, &row(7, 1, 100, "ana@x", false, "image"));
    insert_message(&conn, &row(8, 1, 150, "ana@x", false, "text"));
    insert_message(
        &conn,
        &Msg {
            text: Some("unrelated"),
            ..row(9, 1, 120, "ana@x", false, "text")
        },
    );

    let base = Filter {
        query: "lease".to_string(),
        chats: vec![ChatFilter::Name("Family".to_string())],
        sender: Some(Sender::Name("ANA".to_string())),
        after: Some(100),
        before: Some(200),
        direction: Some(Direction::In),
        kinds: vec!["text".to_string()],
        rank: Rank::Date,
        limit: Some(1),
        cursor: None,
    };
    assert_paged(&conn, &base, &[8, 1]);
    assert_paged(
        &conn,
        &Filter {
            rank: Rank::Relevance,
            ..base.clone()
        },
        &[1, 8],
    );

    let by_id = search(
        &conn,
        &Filter {
            chats: vec![ChatFilter::Id(1)],
            sender: Some(Sender::Jid("ana@x".to_string())),
            limit: Some(50),
            ..base.clone()
        },
    )
    .expect("id and jid");
    assert_eq!(ids_of(&by_id.hits), [8, 1]);
    assert_eq!(by_id.hits[0].sender_jid.as_deref(), Some("ana@x"));
    assert_eq!(by_id.hits[0].sender_name.as_deref(), Some("Ana"));
    assert_eq!(by_id.hits[0].chat_name, "Family");
    assert!(!by_id.hits[0].outgoing);
    assert_eq!(by_id.hits[0].kind, "text");

    let mine = search(
        &conn,
        &Filter {
            sender: Some(Sender::Me),
            direction: None,
            ..base.clone()
        },
    )
    .expect("me");
    assert_eq!(ids_of(&mine.hits), [5]);
    assert!(mine.hits[0].outgoing);
}

#[test]
fn chat_names_resolve_and_failures_use_the_chatref_message() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 7, "Family");
    insert_chat(&conn, 4, "Ana Gómez");
    insert_chat(&conn, 2, "Anabel R");
    insert_chat(&conn, 9, "Work");
    for (id, chat) in [(7, 7), (4, 4), (2, 2), (9, 9)] {
        insert_message(&conn, &text_at(id, chat, id, "alpha"));
    }

    let hits = |chats: Vec<ChatFilter>| {
        search(
            &conn,
            &Filter {
                query: "alpha".to_string(),
                chats,
                rank: Rank::Date,
                limit: Some(50),
                ..Filter::default()
            },
        )
        .expect("search")
    };
    assert_eq!(
        ids_of(&hits(vec![ChatFilter::Name("Family".into())]).hits),
        [7]
    );
    assert_eq!(
        ids_of(&hits(vec![ChatFilter::Name("fam".into())]).hits),
        [7]
    );
    assert_eq!(ids_of(&hits(vec![ChatFilter::Id(7)]).hits), [7]);
    assert_eq!(ids_of(&hits(vec![ChatFilter::Id(4)]).hits), [4]);
    assert_eq!(
        ids_of(
            &hits(vec![
                ChatFilter::Name("Work".into()),
                ChatFilter::Name("Family".into()),
            ])
            .hits
        ),
        [9, 7]
    );

    let ambiguous = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            chats: vec![ChatFilter::Name("Ana".into())],
            ..Filter::default()
        },
    )
    .expect_err("ambiguous");
    assert_eq!(
        chat_message(ambiguous),
        "No chat matches 'Ana'. Candidates: Ana Gómez, Anabel R. Use list_chats to browse."
    );

    let unknown = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            chats: vec![ChatFilter::Id(99)],
            ..Filter::default()
        },
    )
    .expect_err("missing id");
    assert_eq!(
        chat_message(unknown),
        "No chat matches '99'. Use list_chats to browse."
    );

    let numeric_name = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            chats: vec![ChatFilter::Name("7".into())],
            ..Filter::default()
        },
    )
    .expect_err("numeric name");
    assert_eq!(
        chat_message(numeric_name),
        "No chat matches '7'. Use list_chats to browse."
    );
}

#[test]
fn equal_text_pages_once_in_both_rankings() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    // Identical text, so relevance is id order. Date is newest ts, then smaller id.
    for (id, ts) in [(1, 2), (3, 9), (7, 9), (10, 5)] {
        insert_message(&conn, &text_at(id, 1, ts, "alpha"));
    }
    insert_message(&conn, &text_at(4, 1, 100, "beta"));
    insert_message(&conn, &text_at(6, 1, 100, "alphabetical"));

    let relevance = Filter {
        query: "alpha".to_string(),
        rank: Rank::Relevance,
        limit: Some(1),
        ..Filter::default()
    };
    assert_paged(&conn, &relevance, &[1, 3, 7, 10]);
    assert_paged(
        &conn,
        &Filter {
            limit: Some(2),
            ..relevance.clone()
        },
        &[1, 3, 7, 10],
    );
    assert_paged(
        &conn,
        &Filter {
            limit: Some(4),
            ..relevance.clone()
        },
        &[1, 3, 7, 10],
    );

    let first = search(&conn, &relevance).expect("first");
    match first.next {
        Some(Key::Relevance { rank, id }) => {
            assert_eq!(id, 1);
            assert_eq!(rank, bm25(&conn, "alpha", 1));
            assert_eq!(first.hits.last().expect("hit").score, rank);
        }
        other => panic!("expected a relevance cursor, got {other:?}"),
    }
    let after_tie = search(
        &conn,
        &Filter {
            limit: Some(10),
            cursor: Some(Key::Relevance {
                rank: bm25(&conn, "alpha", 3),
                id: 3,
            }),
            ..relevance.clone()
        },
    )
    .expect("after tie");
    assert_eq!(ids_of(&after_tie.hits), [7, 10]);

    let date = Filter {
        query: "alpha".to_string(),
        rank: Rank::Date,
        limit: Some(1),
        ..Filter::default()
    };
    assert_paged(&conn, &date, &[3, 7, 10, 1]);
    assert_paged(
        &conn,
        &Filter {
            limit: Some(3),
            ..date.clone()
        },
        &[3, 7, 10, 1],
    );
    let first_date = search(&conn, &date).expect("first date");
    assert_eq!(first_date.next, Some(Key::Date { ts: 9, id: 3 }));
    let after_date = search(
        &conn,
        &Filter {
            limit: Some(10),
            cursor: Some(Key::Date { ts: 9, id: 3 }),
            ..date
        },
    )
    .expect("after date");
    assert_eq!(ids_of(&after_date.hits), [7, 10, 1]);
}

#[test]
fn repeated_term_outranks_a_single_term_and_date_uses_time() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    insert_message(&conn, &text_at(2, 1, 1, "alpha alpha"));
    insert_message(&conn, &text_at(4, 1, 50, "alpha"));
    insert_message(
        &conn,
        &text_at(
            9,
            1,
            3,
            "alpha beta gamma delta epsilon zeta eta theta iota kappa",
        ),
    );
    insert_message(&conn, &text_at(8, 1, 100, "beta"));

    let relevance = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            rank: Rank::Relevance,
            limit: Some(50),
            ..Filter::default()
        },
    )
    .expect("relevance");
    let ids = ids_of(&relevance.hits);
    assert_eq!(
        ids.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([2, 4, 9])
    );
    let pos = |id: i64| ids.iter().position(|got| *got == id).expect("present");
    assert!(pos(2) < pos(4), "{ids:?}");
    assert!(pos(4) < pos(9), "{ids:?}");

    let dated = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            rank: Rank::Date,
            limit: Some(50),
            ..Filter::default()
        },
    )
    .expect("date");
    assert_eq!(ids_of(&dated.hits), [4, 9, 2]);
}

#[test]
fn limits_default_to_twenty_and_stop_at_one_hundred() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    for id in 1..=25 {
        insert_message(&conn, &text_at(id, 1, id, "alpha"));
    }
    let page = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            ..Filter::default()
        },
    )
    .expect("default");
    assert_eq!(page.hits.len(), 20);
    assert_eq!(ids_of(&page.hits), (1..=20).collect::<Vec<_>>());
    assert_eq!(
        page.next,
        Some(Key::Relevance {
            rank: bm25(&conn, "alpha", 20),
            id: 20
        })
    );
    let rest = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            cursor: page.next,
            ..Filter::default()
        },
    )
    .expect("rest");
    assert_eq!(ids_of(&rest.hits), (21..=25).collect::<Vec<_>>());
    assert!(rest.next.is_none());

    let none = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            limit: Some(0),
            ..Filter::default()
        },
    )
    .expect("zero");
    assert!(none.hits.is_empty());
    assert!(none.next.is_none());

    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    for id in 1..=101 {
        insert_message(&conn, &text_at(id, 1, id, "alpha"));
    }
    for limit in [100, 101, 10_000, u32::MAX] {
        let capped = search(
            &conn,
            &Filter {
                query: "alpha".into(),
                limit: Some(limit),
                ..Filter::default()
            },
        )
        .expect("capped");
        assert_eq!(capped.hits.len(), 100, "limit {limit}");
        assert_eq!(capped.hits[0].id, 1);
        assert_eq!(capped.hits[99].id, 100);
        assert!(matches!(capped.next, Some(Key::Relevance { id: 100, .. })));
    }
    let exact = search(
        &conn,
        &Filter {
            query: "alpha".into(),
            limit: Some(100),
            cursor: Some(Key::Relevance {
                rank: bm25(&conn, "alpha", 100),
                id: 100,
            }),
            ..Filter::default()
        },
    )
    .expect("last page");
    assert_eq!(ids_of(&exact.hits), [101]);
    assert!(exact.next.is_none());
}

#[test]
fn cursor_for_the_other_rank_is_rejected() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    insert_message(&conn, &text_at(1, 1, 1, "alpha"));
    let mismatches = [
        Filter {
            query: "alpha".into(),
            rank: Rank::Date,
            cursor: Some(Key::Relevance { rank: 0.0, id: 1 }),
            ..Filter::default()
        },
        Filter {
            query: "alpha".into(),
            rank: Rank::Relevance,
            cursor: Some(Key::Date { ts: 1, id: 1 }),
            ..Filter::default()
        },
    ];
    for filter in mismatches {
        let err = search(&conn, &filter).expect_err("mismatched cursor");
        assert!(matches!(err, Error::Cursor), "{err}");
        assert!(err.to_string().contains("cursor"), "{err}");
    }
}

#[test]
fn empty_index_returns_no_hits() {
    let (_dir, conn) = open_index();
    let page = search(&conn, &searching("reunion")).expect("empty");
    assert!(page.hits.is_empty());
    assert!(page.next.is_none());
}

#[test]
fn deleted_message_stays_searchable_with_its_media() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "Family");
    insert_person(&conn, "ana@x", Some("Ana"));
    insert_message(
        &conn,
        &Msg {
            id: 3,
            chat_id: 1,
            ts: 40,
            sender_jid: Some("ana@x".into()),
            outgoing: false,
            kind: "image",
            text: Some("lease scan"),
            media_name: Some("scan.jpg"),
            media_size: Some(12),
            reply_to: Some(1),
            deleted: true,
        },
    );
    let page = search(&conn, &searching("lease")).expect("deleted");
    assert_eq!(page.hits.len(), 1);
    let hit = &page.hits[0];
    assert!(hit.deleted);
    assert_eq!(hit.kind, "image");
    assert_eq!(hit.text.as_deref(), Some("lease scan"));
    assert_eq!(hit.media_name.as_deref(), Some("scan.jpg"));
    assert_eq!(hit.media_size, Some(12));
    assert_eq!(hit.reply_to, Some(1));
    assert_eq!(hit.sender_name.as_deref(), Some("Ana"));
    assert!(hit.snippet.contains("[lease]"), "{}", hit.snippet);
}

#[test]
fn long_text_is_snipped_around_twelve_tokens() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "A");
    let mut words = vec!["alpha".to_string()];
    for n in 0..20 {
        words.push(format!("w{n:02}"));
    }
    let text = words.join(" ");
    conn.execute(
        "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
         VALUES (1, 1, 1, 0, 'text', ?1)",
        [&text],
    )
    .expect("insert");
    let page = search(&conn, &searching("alpha")).expect("snippet");
    assert_eq!(page.hits.len(), 1);
    let snippet = &page.hits[0].snippet;
    assert!(snippet.contains("[alpha]"), "{snippet}");
    assert!(snippet.contains('…'), "{snippet}");
    assert!(!snippet.contains("..."), "{snippet}");
    assert!(snippet.contains("w00"), "{snippet}");
    assert!(!snippet.contains("w19"), "{snippet}");
    let tokens = snippet
        .replace(['[', ']', '…'], " ")
        .split_whitespace()
        .count();
    assert_eq!(tokens, 12, "{snippet}");
}

#[derive(Clone, Debug)]
struct PersonRow {
    jid: String,
    name: Option<String>,
}

#[derive(Clone, Debug)]
struct ChatRow {
    id: i64,
    name: String,
}

#[derive(Clone, Debug)]
struct MsgRow {
    id: i64,
    chat_id: i64,
    ts: i64,
    outgoing: bool,
    kind: String,
    sender_jid: Option<String>,
    text: String,
    media_name: Option<String>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    deleted: bool,
}

fn matches_alpha(text: &str) -> bool {
    text.split_whitespace()
        .any(|word| word.eq_ignore_ascii_case("alpha"))
}

fn alpha_scores(conn: &Connection) -> HashMap<i64, f64> {
    let expr = fts_query::expression("alpha");
    let mut stmt = conn
        .prepare("SELECT rowid, bm25(message_fts) FROM message_fts WHERE message_fts MATCH ?1")
        .expect("prepare scores");
    let mut rows = stmt.query([expr]).expect("scores");
    let mut scores = HashMap::new();
    while let Some(row) = rows.next().expect("score row") {
        let id: i64 = row.get(0).expect("id");
        let score: f64 = row.get(1).expect("score");
        assert!(scores.insert(id, score).is_none(), "duplicate fts row {id}");
    }
    scores
}

fn sender_keeps(msg: &MsgRow, sender: &Sender, people: &[PersonRow]) -> bool {
    match sender {
        Sender::Me => msg.outgoing,
        Sender::Jid(jid) => msg.sender_jid.as_ref() == Some(jid),
        Sender::Name(name) => {
            let wanted = name.to_lowercase();
            let jids: Vec<&str> = people
                .iter()
                .filter(|person| {
                    person
                        .name
                        .as_ref()
                        .is_some_and(|stored| stored.to_lowercase() == wanted)
                })
                .map(|person| person.jid.as_str())
                .collect();
            msg.sender_jid
                .as_deref()
                .is_some_and(|jid| jids.contains(&jid))
        }
    }
}

fn keeps(msg: &MsgRow, filter: &Filter, people: &[PersonRow], chats: Option<&[i64]>) -> bool {
    if chats.is_some_and(|ids| !ids.contains(&msg.chat_id)) {
        return false;
    }
    if filter.after.is_some_and(|after| msg.ts < after) {
        return false;
    }
    if filter.before.is_some_and(|before| msg.ts >= before) {
        return false;
    }
    if filter.direction.is_some_and(|direction| {
        let outgoing = direction == Direction::Out;
        msg.outgoing != outgoing
    }) {
        return false;
    }
    if !filter.kinds.is_empty() && !filter.kinds.iter().any(|kind| kind == &msg.kind) {
        return false;
    }
    if filter
        .sender
        .as_ref()
        .is_some_and(|sender| !sender_keeps(msg, sender, people))
    {
        return false;
    }
    true
}

fn by_rank(rank: Rank, scores: &HashMap<i64, f64>, left: &MsgRow, right: &MsgRow) -> Ordering {
    match rank {
        Rank::Date => right.ts.cmp(&left.ts).then(left.id.cmp(&right.id)),
        Rank::Relevance => scores[&left.id]
            .total_cmp(&scores[&right.id])
            .then(left.id.cmp(&right.id)),
    }
}

fn same_hit(hit: &Hit, msg: &MsgRow, chats: &[ChatRow], people: &[PersonRow]) {
    assert_eq!(hit.id, msg.id);
    assert_eq!(hit.chat_id, msg.chat_id);
    let chat_name = chats
        .iter()
        .find(|chat| chat.id == msg.chat_id)
        .expect("chat")
        .name
        .as_str();
    assert_eq!(hit.chat_name, chat_name);
    assert_eq!(hit.ts, msg.ts);
    assert_eq!(hit.outgoing, msg.outgoing);
    assert_eq!(hit.sender_jid, msg.sender_jid);
    let sender_name = msg.sender_jid.as_ref().and_then(|jid| {
        people
            .iter()
            .find(|person| &person.jid == jid)
            .and_then(|person| person.name.clone())
    });
    assert_eq!(hit.sender_name, sender_name);
    assert_eq!(hit.kind, msg.kind);
    assert_eq!(hit.text.as_deref(), Some(msg.text.as_str()));
    assert_eq!(hit.media_name, msg.media_name);
    assert_eq!(hit.media_size, msg.media_size);
    assert_eq!(hit.reply_to, msg.reply_to);
    assert_eq!(hit.deleted, msg.deleted);
    if let Some(word) = msg
        .text
        .split_whitespace()
        .find(|word| word.eq_ignore_ascii_case("alpha"))
    {
        let marked = format!("[{word}]");
        assert!(
            hit.snippet.contains(&marked),
            "snippet {:?} text {:?}",
            hit.snippet,
            msg.text
        );
    }
}

fn ts_strategy() -> impl Strategy<Value = i64> {
    prop_oneof![
        Just(0),
        Just(-1),
        Just(1),
        Just(1_700_000_000),
        -2_000_000_000i64..2_000_000_000,
    ]
}

fn optional_ts() -> impl Strategy<Value = Option<i64>> {
    prop_oneof![Just(None), ts_strategy().prop_map(Some)]
}

fn word_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("alpha".to_string()),
        Just("ALPHA".to_string()),
        Just("Alpha".to_string()),
        "[a-z]{1,8}",
    ]
}

fn kind_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("text".to_string()),
        Just("image".to_string()),
        Just("video".to_string()),
        Just("audio".to_string()),
        Just("voice".to_string()),
        Just("other".to_string()),
        "[a-z]{1,8}",
    ]
}

fn name_strategy() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some(String::new())),
        Just(Some("Ana".to_string())),
        Just(Some("ana".to_string())),
        "[A-Za-z]{0,12}".prop_map(Some),
    ]
}

type MsgParts = (
    i64,
    bool,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    bool,
    Option<usize>,
);

fn msg_strategy() -> impl Strategy<Value = MsgParts> {
    (
        ts_strategy(),
        any::<bool>(),
        kind_strategy(),
        proptest::collection::vec(word_strategy(), 0..8).prop_map(|words| words.join(" ")),
        prop_oneof![
            Just(None),
            "[a-z]{1,8}".prop_map(|name| Some(format!("{name}.bin")))
        ],
        prop_oneof![
            Just(None),
            Just(Some(0i64)),
            (-1_000_000i64..1_000_000).prop_map(Some),
        ],
        prop_oneof![Just(None), any::<i64>().prop_map(Some)],
        any::<bool>(),
        prop_oneof![Just(None), (0usize..6).prop_map(Some)],
    )
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn pages_match_an_independent_filter_and_order(
        chat_base in -500_000i64..500_000,
        chat_count in 1usize..5,
        msg_base in -500_000i64..500_000,
        messages in proptest::collection::vec(msg_strategy(), 0..14),
        people_in in proptest::collection::vec(name_strategy(), 0..5),
        after in optional_ts(),
        before in optional_ts(),
        direction in prop_oneof![
            Just(None),
            Just(Some(Direction::In)),
            Just(Some(Direction::Out)),
        ],
        kinds in proptest::collection::vec(kind_strategy(), 0..3),
        rank in prop_oneof![Just(Rank::Relevance), Just(Rank::Date)],
        limit in 1u32..6,
        chat_mode in 0u8..4,
        sender_mode in 0u8..5,
        sender_pick in 0usize..8,
        name_query in prop_oneof![
            Just("Ana".to_string()),
            Just("ANA".to_string()),
            Just("ana".to_string()),
            Just(String::new()),
            "[A-Za-z]{0,10}",
        ],
    ) {
        let chats: Vec<ChatRow> = (0..chat_count)
            .map(|index| ChatRow {
                id: chat_base + i64::try_from(index).expect("chat count"),
                name: format!("Chat{index}"),
            })
            .collect();
        let people: Vec<PersonRow> = people_in
            .into_iter()
            .enumerate()
            .map(|(index, name)| PersonRow {
                jid: format!("p{index}@s.whatsapp.net"),
                name,
            })
            .collect();
        let msgs: Vec<MsgRow> = messages
            .into_iter()
            .enumerate()
            .map(|(index, (ts, outgoing, kind, text, media_name, media_size, reply_to, deleted, sender_slot))| {
                let sender_jid = match sender_slot {
                    Some(slot) if !people.is_empty() => Some(people[slot % people.len()].jid.clone()),
                    Some(_) | None => {
                        if index % 2 == 0 {
                            Some(format!("s{index}@s.whatsapp.net"))
                        } else {
                            None
                        }
                    }
                };
                MsgRow {
                    id: msg_base + i64::try_from(index).expect("message count"),
                    chat_id: chats[index % chats.len()].id,
                    ts,
                    outgoing,
                    kind,
                    sender_jid,
                    text,
                    media_name,
                    media_size,
                    reply_to,
                    deleted,
                }
            })
            .collect();

        let (_dir, conn) = open_index();
        for chat in &chats {
            insert_chat(&conn, chat.id, &chat.name);
        }
        for person in &people {
            insert_person(&conn, &person.jid, person.name.as_deref());
        }
        for msg in &msgs {
            conn.execute(
                "INSERT INTO message (
                    id, chat_id, ts, sender_jid, outgoing, kind, text,
                    media_name, media_size, reply_to, deleted
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                (
                    msg.id,
                    msg.chat_id,
                    msg.ts,
                    msg.sender_jid.as_deref(),
                    i64::from(msg.outgoing),
                    msg.kind.as_str(),
                    msg.text.as_str(),
                    msg.media_name.as_deref(),
                    msg.media_size,
                    msg.reply_to,
                    i64::from(msg.deleted),
                ),
            )
            .expect("insert message");
        }

        let scores = alpha_scores(&conn);
        for msg in &msgs {
            prop_assert_eq!(
                scores.contains_key(&msg.id),
                matches_alpha(&msg.text),
                "id {} text {:?}",
                msg.id,
                msg.text
            );
        }

        if chat_mode == 3 {
            let missing = chats.iter().map(|chat| chat.id).min().expect("chat") - 1;
            let err = search(
                &conn,
                &Filter {
                    query: "alpha".to_string(),
                    chats: vec![ChatFilter::Id(missing)],
                    limit: Some(limit),
                    ..Filter::default()
                },
            )
            .expect_err("unknown chat");
            let message = chat_message(err);
            prop_assert!(message.contains(&missing.to_string()));
            prop_assert!(message.contains("list_chats"));
            return Ok(());
        }

        let chat_ids: Vec<i64> = match chat_mode {
            0 => Vec::new(),
            1 => vec![chats[sender_pick % chats.len()].id],
            _ => vec![
                chats[sender_pick % chats.len()].id,
                chats[(sender_pick + 1) % chats.len()].id,
            ],
        };
        let sender = match sender_mode {
            0 => None,
            1 => Some(Sender::Me),
            2 => Some(Sender::Jid(
                people
                    .get(sender_pick % people.len().max(1))
                    .map(|person| person.jid.clone())
                    .unwrap_or_else(|| format!("ghost-{sender_pick}@s.whatsapp.net")),
            )),
            3 => Some(Sender::Name(name_query.clone())),
            _ => Some(Sender::Jid(format!("ghost-{sender_pick}@s.whatsapp.net"))),
        };
        let filter = Filter {
            query: "alpha".to_string(),
            chats: chat_ids.iter().copied().map(ChatFilter::Id).collect(),
            sender,
            after,
            before,
            direction,
            kinds,
            rank,
            limit: Some(limit),
            cursor: None,
        };
        let chat_scope = if chat_ids.is_empty() {
            None
        } else {
            Some(chat_ids.as_slice())
        };
        let mut expected: Vec<MsgRow> = msgs
            .iter()
            .filter(|msg| keeps(msg, &filter, &people, chat_scope) && scores.contains_key(&msg.id))
            .cloned()
            .collect();
        expected.sort_by(|left, right| by_rank(rank, &scores, left, right));

        let mut cursor = None;
        let mut offset = 0;
        for _step in 0..=expected.len() {
            let page = search(
                &conn,
                &Filter {
                    cursor: cursor.clone(),
                    ..filter.clone()
                },
            )
            .expect("page");
            if offset == expected.len() {
                prop_assert!(page.hits.is_empty());
                prop_assert!(page.next.is_none());
                break;
            }
            let end = (offset + limit as usize).min(expected.len());
            prop_assert_eq!(page.hits.len(), end - offset);
            for (hit, msg) in page.hits.iter().zip(&expected[offset..end]) {
                same_hit(hit, msg, &chats, &people);
            }
            match (&page.next, rank) {
                (Some(Key::Relevance { rank: key_rank, id }), Rank::Relevance) => {
                    prop_assert_eq!(*id, expected[end - 1].id);
                    prop_assert_eq!(*key_rank, scores[id]);
                    prop_assert_eq!(page.hits.last().expect("hit").score, *key_rank);
                }
                (Some(Key::Date { ts, id }), Rank::Date) => {
                    prop_assert_eq!(*id, expected[end - 1].id);
                    prop_assert_eq!(*ts, expected[end - 1].ts);
                }
                (None, _) => {}
                (other, _) => prop_assert!(false, "cursor {other:?} for {rank:?}"),
            }
            offset = end;
            if offset == expected.len() {
                prop_assert!(page.next.is_none());
                break;
            }
            cursor = Some(page.next.expect("cursor"));
        }

        if expected.len() >= 2 {
            let anchor = &expected[expected.len() / 2 - 1];
            let cursor = match rank {
                Rank::Relevance => Key::Relevance {
                    rank: scores[&anchor.id],
                    id: anchor.id,
                },
                Rank::Date => Key::Date {
                    ts: anchor.ts,
                    id: anchor.id,
                },
            };
            let page = search(
                &conn,
                &Filter {
                    cursor: Some(cursor),
                    limit: Some(50),
                    ..filter
                },
            )
            .expect("suffix");
            let rest = &expected[expected.len() / 2..];
            prop_assert_eq!(page.hits.len(), rest.len());
            for (hit, msg) in page.hits.iter().zip(rest) {
                same_hit(hit, msg, &chats, &people);
            }
            prop_assert!(page.next.is_none());
        }
    }
}
