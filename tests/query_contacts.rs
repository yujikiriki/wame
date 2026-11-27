//! `list_contacts` over the index (FR-020, FR-024, FR-036).
//!
//! Rows are inserted directly. Scope has already dropped an excluded contact's
//! direct chat; this query only reads the index.
//!
//! The property test's expected rows are computed in Rust from those inserts.
//! They are not produced by the SQL under test.

use std::cmp::Ordering;

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use wa_mcp::index::open_writer;
use wa_mcp::index::query::contacts::{Contact, ContactChat, Filter, Key, list};

fn open_index() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_writer(&dir.path().join("index.db")).expect("index");
    (dir, conn)
}

#[derive(Clone, Debug)]
struct PersonRow {
    jid: String,
    name: Option<String>,
    phone: Option<String>,
    is_me: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChatKind {
    Direct,
    Group,
    Broadcast,
}

#[derive(Clone, Debug)]
struct ChatRow {
    id: i64,
    jid: String,
    name: String,
    kind: ChatKind,
    archived: bool,
}

#[derive(Clone, Debug)]
struct MessageRow {
    id: i64,
    chat_id: i64,
    sender_jid: Option<String>,
    deleted: bool,
}

fn kind_label(kind: ChatKind) -> &'static str {
    match kind {
        ChatKind::Direct => "direct",
        ChatKind::Group => "group",
        ChatKind::Broadcast => "broadcast",
    }
}

fn insert_person(conn: &Connection, person: &PersonRow) {
    conn.execute(
        "INSERT INTO person (jid, name, phone, is_me) VALUES (?1, ?2, ?3, ?4)",
        (
            person.jid.as_str(),
            person.name.as_deref(),
            person.phone.as_deref(),
            i64::from(person.is_me),
        ),
    )
    .expect("insert person");
}

fn insert_chat(conn: &Connection, chat: &ChatRow) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind, archived) VALUES (?1, ?2, ?3, ?4, ?5)",
        (
            chat.id,
            chat.jid.as_str(),
            chat.name.as_str(),
            kind_label(chat.kind),
            i64::from(chat.archived),
        ),
    )
    .expect("insert chat");
}

fn insert_message(conn: &Connection, message: &MessageRow) {
    conn.execute(
        "INSERT INTO message (id, chat_id, ts, sender_jid, outgoing, kind, text, deleted) \
         VALUES (?1, ?2, 0, ?3, ?4, 'text', NULL, ?5)",
        (
            message.id,
            message.chat_id,
            message.sender_jid.as_deref(),
            i64::from(message.sender_jid.is_none()),
            i64::from(message.deleted),
        ),
    )
    .expect("insert message");
}

fn load(conn: &Connection, people: &[PersonRow], chats: &[ChatRow], messages: &[MessageRow]) {
    for chat in chats {
        insert_chat(conn, chat);
    }
    for person in people {
        insert_person(conn, person);
    }
    for message in messages {
        insert_message(conn, message);
    }
}

fn person(jid: &str, name: Option<&str>, phone: Option<&str>, is_me: bool) -> PersonRow {
    PersonRow {
        jid: jid.to_string(),
        name: name.map(str::to_string),
        phone: phone.map(str::to_string),
        is_me,
    }
}

fn chat(id: i64, jid: &str, name: &str, kind: ChatKind, archived: bool) -> ChatRow {
    ChatRow {
        id,
        jid: jid.to_string(),
        name: name.to_string(),
        kind,
        archived,
    }
}

fn message(id: i64, chat_id: i64, sender_jid: Option<&str>, deleted: bool) -> MessageRow {
    MessageRow {
        id,
        chat_id,
        sender_jid: sender_jid.map(str::to_string),
        deleted,
    }
}

fn listed(limit: u32, name_substring: Option<&str>) -> Filter {
    Filter {
        name_substring: name_substring.map(str::to_string),
        limit: Some(limit),
        after: None,
    }
}

fn jids_of(contacts: &[Contact]) -> Vec<&str> {
    contacts
        .iter()
        .map(|contact| contact.jid.as_str())
        .collect()
}

fn contact_chat(id: i64, name: &str) -> ContactChat {
    ContactChat {
        id,
        name: name.to_string(),
    }
}

#[test]
fn empty_index_returns_no_contacts() {
    let (_dir, conn) = open_index();
    let page = list(&conn, &Filter::default()).expect("page");
    assert!(page.contacts.is_empty());
    assert!(page.next.is_none());
}

#[test]
fn name_part_returns_the_contact_with_the_direct_chat_and_both_groups() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("ana@s.whatsapp.net", Some("Ana Gómez"), Some("555"), false),
            person("bea@s.whatsapp.net", Some("Bea"), None, false),
        ],
        &[
            chat(
                10,
                "ana@s.whatsapp.net",
                "Ana Gómez",
                ChatKind::Direct,
                false,
            ),
            chat(11, "book@g.us", "Book club", ChatKind::Group, false),
            chat(12, "neighbors@g.us", "Neighbors", ChatKind::Group, false),
            chat(13, "bea@s.whatsapp.net", "Bea", ChatKind::Direct, false),
        ],
        &[
            message(1, 10, Some("ana@s.whatsapp.net"), false),
            message(2, 10, Some("ana@s.whatsapp.net"), false),
            message(3, 11, Some("ana@s.whatsapp.net"), false),
            message(4, 12, Some("ana@s.whatsapp.net"), false),
        ],
    );

    let page = list(&conn, &listed(50, Some("ómez"))).expect("page");
    assert!(page.next.is_none());
    assert_eq!(
        page.contacts,
        vec![Contact {
            jid: "ana@s.whatsapp.net".into(),
            name: "Ana Gómez".into(),
            phone: Some("555".into()),
            chats: vec![
                contact_chat(10, "Ana Gómez"),
                contact_chat(11, "Book club"),
                contact_chat(12, "Neighbors"),
            ],
        }]
    );

    let by_ascii_case = list(&conn, &listed(50, Some("ANA"))).expect("page");
    assert_eq!(jids_of(&by_ascii_case.contacts), ["ana@s.whatsapp.net"]);
    assert_eq!(by_ascii_case.contacts[0].chats.len(), 3);
}

#[test]
fn excluded_contact_is_listed_with_group_chats_only() {
    // The direct chat is already gone from the index. Group messages stay.
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("luis@s.whatsapp.net", Some("Luis Mora"), Some("300"), false),
            person("solo@s.whatsapp.net", Some("Solo"), None, false),
            person("rita@s.whatsapp.net", Some("Rita"), None, false),
        ],
        &[
            chat(1, "family@g.us", "Family", ChatKind::Group, false),
            chat(2, "work@g.us", "Work", ChatKind::Group, false),
            chat(3, "solo@s.whatsapp.net", "Solo", ChatKind::Group, false),
            chat(4, "rita@s.whatsapp.net", "Rita", ChatKind::Direct, false),
        ],
        &[
            message(1, 1, Some("luis@s.whatsapp.net"), false),
            message(2, 2, Some("luis@s.whatsapp.net"), false),
        ],
    );

    let page = list(&conn, &listed(50, None)).expect("page");
    assert!(page.next.is_none());
    assert_eq!(
        page.contacts,
        vec![
            Contact {
                jid: "luis@s.whatsapp.net".into(),
                name: "Luis Mora".into(),
                phone: Some("300".into()),
                chats: vec![contact_chat(1, "Family"), contact_chat(2, "Work")],
            },
            Contact {
                jid: "rita@s.whatsapp.net".into(),
                name: "Rita".into(),
                phone: None,
                chats: vec![contact_chat(4, "Rita")],
            },
        ]
    );
}

#[test]
fn direct_chat_is_listed_when_every_message_is_outgoing() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("bob@s.whatsapp.net", Some("Bob"), None, false),
            person("carol@s.whatsapp.net", Some("Carol"), None, false),
        ],
        &[
            chat(1, "bob@s.whatsapp.net", "Bob", ChatKind::Direct, true),
            chat(2, "other@g.us", "Other", ChatKind::Group, false),
        ],
        &[message(1, 1, None, false)],
    );

    let page = list(&conn, &listed(50, None)).expect("page");
    assert_eq!(
        page.contacts,
        vec![Contact {
            jid: "bob@s.whatsapp.net".into(),
            name: "Bob".into(),
            phone: None,
            chats: vec![contact_chat(1, "Bob")],
        }]
    );
}

#[test]
fn population_is_a_message_or_a_direct_chat() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("book@s.whatsapp.net", Some("Address only"), None, false),
            person("same@s.whatsapp.net", Some("Same Jid"), None, false),
            person("me@s.whatsapp.net", Some("Me"), None, true),
            person("owner@s.whatsapp.net", Some("Owner"), Some("111"), true),
            person("dan@s.whatsapp.net", Some("Dan"), None, false),
        ],
        &[
            chat(
                1,
                "same@s.whatsapp.net",
                "Not direct",
                ChatKind::Group,
                false,
            ),
            chat(2, "owner@s.whatsapp.net", "Owner", ChatKind::Direct, false),
            chat(3, "cast@broadcast", "Alerts", ChatKind::Broadcast, false),
        ],
        &[
            message(1, 3, Some("ghost@s.whatsapp.net"), false),
            message(2, 3, Some("dan@s.whatsapp.net"), true),
        ],
    );

    let page = list(&conn, &listed(50, None)).expect("page");
    assert_eq!(
        jids_of(&page.contacts),
        ["dan@s.whatsapp.net", "owner@s.whatsapp.net"]
    );
    assert_eq!(page.contacts[0].chats, vec![contact_chat(3, "Alerts")]);
    assert_eq!(page.contacts[1].phone.as_deref(), Some("111"));
    assert_eq!(page.contacts[1].chats, vec![contact_chat(2, "Owner")]);
}

#[test]
fn a_chat_is_listed_once_when_several_messages_point_at_it() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[person("eve@s.whatsapp.net", Some("Eve"), None, false)],
        &[
            chat(4, "eve@s.whatsapp.net", "Eve", ChatKind::Direct, false),
            chat(5, "quiet@g.us", "Quiet", ChatKind::Group, false),
        ],
        &[
            message(1, 4, Some("eve@s.whatsapp.net"), false),
            message(2, 4, Some("eve@s.whatsapp.net"), true),
            message(3, 4, None, false),
        ],
    );

    let page = list(&conn, &listed(50, None)).expect("page");
    assert_eq!(
        page.contacts,
        vec![Contact {
            jid: "eve@s.whatsapp.net".into(),
            name: "Eve".into(),
            phone: None,
            chats: vec![contact_chat(4, "Eve")],
        }]
    );
}

#[test]
fn name_substring_is_literal_and_ascii_case_insensitive() {
    let (_dir, conn) = open_index();
    let rows = [
        ("1@x", "100%", "100"),
        ("2@x", "100", "100"),
        ("3@x", "a_b", "999"),
        ("4@x", "ab", "ab"),
        ("5@x", "a\\b", "a\\b"),
        ("6@x", "MiXeD", "555"),
        ("7@x", "José", "jose"),
    ];
    for (index, (jid, name, phone)) in rows.iter().enumerate() {
        let id = i64::try_from(index + 1).expect("id");
        load(
            &conn,
            &[person(jid, Some(name), Some(phone), false)],
            &[chat(id, jid, name, ChatKind::Direct, false)],
            &[],
        );
    }

    let ids = |needle: &str| -> Vec<String> {
        list(&conn, &listed(50, Some(needle)))
            .expect("page")
            .contacts
            .into_iter()
            .map(|contact| contact.jid)
            .collect()
    };
    assert_eq!(ids("%"), ["1@x"]);
    assert_eq!(ids("_"), ["3@x"]);
    assert_eq!(ids("\\"), ["5@x"]);
    assert_eq!(ids("ixE"), ["6@x"]);
    assert_eq!(ids("00"), ["2@x", "1@x"]);
    assert_eq!(ids("josé"), ["7@x"]);
    assert!(ids("JOSE").is_empty());
    assert_eq!(ids("e"), ["6@x"]);
    assert!(ids("É").is_empty());
    assert!(ids("999").is_empty());
    assert!(ids("1@x").is_empty());
    assert_eq!(
        jids_of(&list(&conn, &listed(50, Some(""))).expect("page").contacts).len(),
        rows.len()
    );
    assert_eq!(
        jids_of(&list(&conn, &listed(50, None)).expect("page").contacts).len(),
        rows.len()
    );
}

#[test]
fn contacts_and_their_chats_sort_by_bytes_then_id() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("a", Some("A"), None, false),
            person("b", Some("A"), None, false),
            person("b2", Some("B"), None, false),
            person("z", Some("z"), None, false),
            person("e", Some("é"), None, false),
        ],
        &[
            chat(9, "a", "A", ChatKind::Direct, false),
            chat(5, "g5@g.us", "M", ChatKind::Group, false),
            chat(2, "g2@g.us", "M", ChatKind::Group, false),
            chat(1, "g1@g.us", "z", ChatKind::Group, false),
            chat(8, "cast@broadcast", "é", ChatKind::Broadcast, false),
            chat(20, "b", "other", ChatKind::Direct, false),
            chat(21, "b2", "other", ChatKind::Direct, false),
            chat(22, "z", "other", ChatKind::Direct, false),
            chat(23, "e", "other", ChatKind::Direct, false),
        ],
        &[
            message(1, 5, Some("a"), false),
            message(2, 2, Some("a"), false),
            message(3, 1, Some("a"), false),
            message(4, 8, Some("a"), false),
        ],
    );

    let page = list(&conn, &listed(50, None)).expect("page");
    assert_eq!(jids_of(&page.contacts), ["a", "b", "b2", "z", "e"]);
    assert_eq!(
        page.contacts[0].chats,
        vec![
            contact_chat(9, "A"),
            contact_chat(2, "M"),
            contact_chat(5, "M"),
            contact_chat(1, "z"),
            contact_chat(8, "é"),
        ]
    );
}

#[test]
fn null_name_sorts_with_empty_and_the_jid_breaks_the_tie() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("m", None, Some("1"), false),
            person("a", Some(""), None, false),
            person("b", Some("b"), None, false),
        ],
        &[
            chat(1, "m", "m", ChatKind::Direct, false),
            chat(2, "a", "a", ChatKind::Direct, false),
            chat(3, "b", "b", ChatKind::Direct, false),
        ],
        &[],
    );

    let page = list(&conn, &listed(1, None)).expect("page");
    assert_eq!(page.contacts[0].jid, "a");
    assert_eq!(page.contacts[0].name, "");
    assert_eq!(page.contacts[0].phone, None);
    assert_eq!(
        page.next,
        Some(Key {
            name: String::new(),
            jid: "a".into(),
        })
    );
    let rest = list(
        &conn,
        &Filter {
            limit: Some(10),
            after: page.next,
            ..Filter::default()
        },
    )
    .expect("page");
    assert_eq!(jids_of(&rest.contacts), ["m", "b"]);
    assert_eq!(rest.contacts[0].name, "");
    assert_eq!(rest.contacts[0].phone.as_deref(), Some("1"));
    assert!(rest.next.is_none());

    assert!(
        list(&conn, &listed(50, Some("a")))
            .expect("page")
            .contacts
            .is_empty()
    );
    assert_eq!(
        jids_of(&list(&conn, &listed(50, Some("b"))).expect("page").contacts),
        ["b"]
    );
    assert_eq!(
        jids_of(&list(&conn, &listed(50, Some(""))).expect("page").contacts).len(),
        3
    );
}

fn assert_paged_jids(conn: &Connection, base: &Filter, expected: &[&str]) {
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
            assert!(page.contacts.is_empty());
            assert!(page.next.is_none());
            break;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(jids_of(&page.contacts), expected[offset..end]);
        offset = end;
        if offset == expected.len() {
            assert!(page.next.is_none());
            break;
        }
        let next = page.next.expect("cursor when rows remain");
        assert_eq!(next.jid, expected[offset - 1]);
        after = Some(next);
    }
}

#[test]
fn each_page_returns_every_matching_contact_once() {
    let (_dir, conn) = open_index();
    load(
        &conn,
        &[
            person("b@x", Some("Ann"), None, false),
            person("a@x", Some("Ann"), None, false),
            person("m@x", Some("Ann"), None, false),
            person("c@x", Some("Bea"), None, false),
            person("e@x", Some("Cara"), None, false),
            person("d@x", Some("ann"), None, false),
            person("zzz", Some("Ann"), None, false),
        ],
        &[
            chat(1, "b@x", "b", ChatKind::Direct, false),
            chat(2, "a@x", "a", ChatKind::Direct, false),
            chat(3, "group@g.us", "Group", ChatKind::Group, false),
            chat(4, "c@x", "c", ChatKind::Direct, false),
            chat(5, "e@x", "e", ChatKind::Direct, false),
            chat(6, "d@x", "d", ChatKind::Direct, false),
        ],
        &[message(1, 3, Some("m@x"), false)],
    );

    let everyone = ["a@x", "b@x", "m@x", "c@x", "e@x", "d@x"];
    assert_paged_jids(&conn, &listed(1, None), &everyone);
    assert_paged_jids(&conn, &listed(2, None), &everyone);
    assert_paged_jids(&conn, &listed(6, None), &everyone);

    let ann = ["a@x", "b@x", "m@x", "d@x"];
    assert_paged_jids(&conn, &listed(1, Some("ann")), &ann);
    assert_paged_jids(&conn, &listed(2, Some("ann")), &ann);

    let first = list(&conn, &listed(1, None)).expect("page");
    assert_eq!(
        first.next,
        Some(Key {
            name: "Ann".into(),
            jid: "a@x".into(),
        })
    );
    let after_tie = list(
        &conn,
        &Filter {
            name_substring: Some("ann".into()),
            limit: Some(10),
            after: Some(Key {
                name: "Ann".into(),
                jid: "a@x".into(),
            }),
        },
    )
    .expect("page");
    assert_eq!(jids_of(&after_tie.contacts), ["b@x", "m@x", "d@x"]);
    assert!(after_tie.next.is_none());

    let done = list(
        &conn,
        &Filter {
            limit: Some(10),
            after: Some(Key {
                name: "ann".into(),
                jid: "d@x".into(),
            }),
            ..Filter::default()
        },
    )
    .expect("page");
    assert!(done.contacts.is_empty());
    assert!(done.next.is_none());
}

#[test]
fn omitted_limit_is_fifty_and_larger_requests_stop_at_two_hundred() {
    let (_dir, conn) = open_index();
    for id in 0..60 {
        let label = format!("n{id:04}");
        let jid = format!("p{id:04}");
        load(
            &conn,
            &[person(&jid, Some(&label), None, false)],
            &[chat(id, &jid, &label, ChatKind::Direct, false)],
            &[],
        );
    }
    let page = list(&conn, &Filter::default()).expect("page");
    assert_eq!(page.contacts.len(), 50);
    assert_eq!(page.contacts[0].jid, "p0000");
    assert_eq!(page.contacts[49].jid, "p0049");
    assert_eq!(
        page.next,
        Some(Key {
            name: "n0049".into(),
            jid: "p0049".into(),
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
    assert_eq!(
        jids_of(&rest.contacts),
        (50..60)
            .map(|id| format!("p{id:04}"))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert!(rest.next.is_none());

    let none = list(
        &conn,
        &Filter {
            limit: Some(0),
            ..Filter::default()
        },
    )
    .expect("page");
    assert!(none.contacts.is_empty());
    assert!(none.next.is_none());

    let (_dir, conn) = open_index();
    for id in 0..200 {
        let label = format!("n{id:04}");
        let jid = format!("p{id:04}");
        load(
            &conn,
            &[person(&jid, Some(&label), None, false)],
            &[chat(id, &jid, &label, ChatKind::Direct, false)],
            &[],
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
    assert_eq!(exact.contacts.len(), 200);
    assert!(exact.next.is_none());

    let label = "n0200";
    load(
        &conn,
        &[person("p0200", Some(label), None, false)],
        &[chat(200, "p0200", label, ChatKind::Direct, false)],
        &[],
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
        assert_eq!(capped.contacts.len(), 200, "limit {limit}");
        assert_eq!(capped.contacts[0].jid, "p0000");
        assert_eq!(capped.contacts[199].jid, "p0199");
        assert_eq!(
            capped.next,
            Some(Key {
                name: "n0199".into(),
                jid: "p0199".into(),
            })
        );
    }
}

/// Display name used for matching and ordering. A missing name is blank.
fn shown_name(name: &Option<String>) -> String {
    name.clone().unwrap_or_default()
}

/// FR-020 / data-model: a person needs a message or a direct chat in the index.
fn qualifies(person: &PersonRow, chats: &[ChatRow], messages: &[MessageRow]) -> bool {
    let sent = messages
        .iter()
        .any(|message| message.sender_jid.as_deref() == Some(person.jid.as_str()));
    let direct = chats
        .iter()
        .any(|chat| chat.kind == ChatKind::Direct && chat.jid == person.jid);
    sent || direct
}

fn name_matches(name: &str, needle: &Option<String>) -> bool {
    match needle {
        None => true,
        Some(text) if text.is_empty() => true,
        Some(text) => name
            .to_ascii_lowercase()
            .contains(&text.to_ascii_lowercase()),
    }
}

fn chats_for(person: &PersonRow, chats: &[ChatRow], messages: &[MessageRow]) -> Vec<ContactChat> {
    let mut found = Vec::new();
    for chat in chats {
        let sent = messages.iter().any(|message| {
            message.chat_id == chat.id && message.sender_jid.as_deref() == Some(person.jid.as_str())
        });
        let direct = chat.kind == ChatKind::Direct && chat.jid == person.jid;
        if sent || direct {
            found.push(ContactChat {
                id: chat.id,
                name: chat.name.clone(),
            });
        }
    }
    found.sort_by(|left, right| {
        left.name
            .as_bytes()
            .cmp(right.name.as_bytes())
            .then(left.id.cmp(&right.id))
    });
    found
}

fn contact_order(left: &PersonRow, right: &PersonRow) -> Ordering {
    shown_name(&left.name)
        .as_bytes()
        .cmp(shown_name(&right.name).as_bytes())
        .then(left.jid.as_bytes().cmp(right.jid.as_bytes()))
}

fn expected_contacts(
    people: &[PersonRow],
    chats: &[ChatRow],
    messages: &[MessageRow],
    needle: &Option<String>,
) -> Vec<Contact> {
    let mut kept: Vec<&PersonRow> = people
        .iter()
        .filter(|person| qualifies(person, chats, messages))
        .filter(|person| name_matches(&shown_name(&person.name), needle))
        .collect();
    kept.sort_by(|left, right| contact_order(left, right));
    kept.into_iter()
        .map(|person| Contact {
            jid: person.jid.clone(),
            name: shown_name(&person.name),
            phone: person.phone.clone(),
            chats: chats_for(person, chats, messages),
        })
        .collect()
}

fn same(contact: &Contact, expected: &Contact) {
    assert_eq!(contact.jid, expected.jid);
    assert_eq!(contact.name, expected.name);
    assert_eq!(contact.phone, expected.phone);
    assert_eq!(contact.chats, expected.chats);
}

fn assert_pages_match(conn: &Connection, filter: &Filter, expected: &[Contact]) {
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
            assert!(page.contacts.is_empty());
            assert!(page.next.is_none());
            return;
        }
        let end = (offset + limit).min(expected.len());
        assert_eq!(page.contacts.len(), end - offset);
        for (contact, want) in page.contacts.iter().zip(&expected[offset..end]) {
            same(contact, want);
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
        Just("\\".to_string()),
        Just("a".to_string()),
        Just("A".to_string()),
        Just("é".to_string()),
        Just("É".to_string()),
        Just("🎉".to_string()),
        "[ -~]{0,24}",
    ]
}

fn optional_name() -> impl Strategy<Value = Option<String>> {
    prop_oneof![Just(None), name_strategy().prop_map(Some),]
}

fn optional_phone() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some(String::new())),
        "[0-9]{1,16}".prop_map(Some),
    ]
}

/// Unit separator keeps generated ids unique without appearing in the text strategy.
const SEP: char = '\u{1f}';

#[derive(Debug)]
struct World {
    people: Vec<PersonRow>,
    chats: Vec<ChatRow>,
    messages: Vec<MessageRow>,
}

fn world_strategy() -> impl Strategy<Value = World> {
    (
        -1_000_000_000_000_000i64..1_000_000_000_000_000,
        -1_000_000_000_000_000i64..1_000_000_000_000_000,
        proptest::collection::vec(
            (
                optional_name(),
                optional_phone(),
                any::<bool>(),
                name_strategy(),
            ),
            0..16,
        ),
        proptest::collection::vec(
            (
                name_strategy(),
                name_strategy(),
                0u8..3,
                any::<bool>(),
                prop_oneof![2 => Just(None), 3 => (0usize..32).prop_map(Some)],
            ),
            0..12,
        ),
        proptest::collection::vec((0u8..5, 0usize..64, any::<bool>(), name_strategy()), 0..24),
    )
        .prop_map(|(chat_base, message_base, people, chats, messages)| {
            let people: Vec<PersonRow> = people
                .into_iter()
                .enumerate()
                .map(|(index, (name, phone, is_me, body))| PersonRow {
                    jid: format!("p{SEP}{body}{SEP}{index}"),
                    name,
                    phone,
                    is_me,
                })
                .collect();
            let chats: Vec<ChatRow> = chats
                .into_iter()
                .enumerate()
                .map(|(index, (body, name, kind_code, archived, link))| {
                    let kind = match kind_code {
                        0 => ChatKind::Direct,
                        1 => ChatKind::Group,
                        _ => ChatKind::Broadcast,
                    };
                    let linked = link.and_then(|slot| people.get(slot));
                    let jid = match (kind, linked) {
                        (ChatKind::Direct, Some(person)) => person.jid.clone(),
                        _ => format!("c{SEP}{body}{SEP}{index}"),
                    };
                    ChatRow {
                        id: chat_base + i64::try_from(index).expect("chat count"),
                        jid,
                        name,
                        kind,
                        archived,
                    }
                })
                .collect();
            let messages = if chats.is_empty() {
                Vec::new()
            } else {
                messages
                    .into_iter()
                    .enumerate()
                    .map(|(index, (sender_code, chat_slot, deleted, body))| {
                        let sender_jid = match sender_code {
                            0 => None,
                            1 | 2 => people
                                .get(chat_slot % people.len().max(1))
                                .map(|person| person.jid.clone())
                                .or_else(|| Some(format!("g{SEP}{body}{SEP}{index}"))),
                            _ => Some(format!("g{SEP}{body}{SEP}{index}")),
                        };
                        MessageRow {
                            id: message_base + i64::try_from(index).expect("message count"),
                            chat_id: chats[chat_slot % chats.len()].id,
                            sender_jid,
                            deleted,
                        }
                    })
                    .collect()
            };
            World {
                people,
                chats,
                messages,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn pages_match_an_independent_population(
        world in world_strategy(),
        needle in prop_oneof![
            Just(None),
            Just(Some(String::new())),
            Just(Some("%".to_string())),
            Just(Some("_".to_string())),
            Just(Some("\\".to_string())),
            Just(Some("a".to_string())),
            Just(Some("A".to_string())),
            Just(Some("é".to_string())),
            "[ -~]{0,4}".prop_map(Some),
        ],
        limit in 1u32..6,
    ) {
        let (_dir, conn) = open_index();
        load(&conn, &world.people, &world.chats, &world.messages);
        let filter = Filter {
            name_substring: needle.clone(),
            limit: Some(limit),
            after: None,
        };
        let expected = expected_contacts(&world.people, &world.chats, &world.messages, &needle);
        assert_pages_match(&conn, &filter, &expected);
        if expected.len() >= 2 {
            let anchor = &expected[expected.len() / 2 - 1];
            let page = list(
                &conn,
                &Filter {
                    name_substring: needle,
                    limit: Some(200),
                    after: Some(Key {
                        name: anchor.name.clone(),
                        jid: anchor.jid.clone(),
                    }),
                },
            )
            .expect("suffix");
            let rest = &expected[expected.len() / 2..];
            assert_eq!(page.contacts.len(), rest.len());
            for (contact, want) in page.contacts.iter().zip(rest) {
                same(contact, want);
            }
            assert!(page.next.is_none());
        }
    }
}
