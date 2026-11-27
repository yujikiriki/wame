// The shared fixture exposes helpers this test does not call.
#[allow(dead_code)]
mod support;

use std::collections::BTreeMap;
use std::path::Path;

use proptest::prelude::*;
use rusqlite::{Connection, OpenFlags, params};
use support::fixture::{Options, build};
use tempfile::TempDir;
use wa_mcp::index::rows::{SourceChat, SourceMessage, SourcePerson, SyncBatch};
use wa_mcp::source::decode;
use wa_mcp::source::mapping::Column;
use wa_mcp::source::schema;

const CONTACT: &str = "15550002222@s.whatsapp.net";
const MEMBER: &str = "15550004444@s.whatsapp.net";
const ORPHAN: &str = "15550003333@s.whatsapp.net";
const ARCHIVED_JID: &str = "15550006666@s.whatsapp.net";
const GROUP_JID: &str = "120363000000000001@g.us";
const BROADCAST_JID: &str = "15550005555@broadcast";
const OWN: &str = "15550001111@s.whatsapp.net";

const STORAGE_SQL: &str = "
CREATE TABLE ZWAMESSAGE (
    Z_PK INTEGER PRIMARY KEY,
    ZCHATSESSION INTEGER,
    ZTEXT TEXT,
    ZISFROMME INTEGER,
    ZMESSAGEDATE REAL,
    ZFROMJID TEXT,
    ZGROUPMEMBER INTEGER,
    ZMESSAGETYPE INTEGER,
    ZSTANZAID TEXT,
    ZPUSHNAME TEXT,
    ZMEDIAITEM INTEGER,
    ZPARENTMESSAGE INTEGER
);
CREATE TABLE ZWACHATSESSION (
    Z_PK INTEGER PRIMARY KEY,
    ZCONTACTJID TEXT,
    ZSESSIONTYPE INTEGER,
    ZPARTNERNAME TEXT,
    ZARCHIVED INTEGER,
    ZLASTMESSAGEDATE REAL
);
CREATE TABLE ZWAGROUPMEMBER (
    Z_PK INTEGER PRIMARY KEY,
    ZMEMBERJID TEXT,
    ZCONTACTNAME TEXT
);
CREATE TABLE ZWAMEDIAITEM (
    Z_PK INTEGER PRIMARY KEY,
    ZTITLE TEXT,
    ZMEDIALOCALPATH TEXT,
    ZFILESIZE INTEGER
);
CREATE TABLE ZWAPROFILEPUSHNAME (
    ZJID TEXT,
    ZPUSHNAME TEXT
);
";

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Cocoa seconds to Unix seconds, toward zero, without a float-to-int cast.
fn unix_oracle(cocoa: f64) -> i64 {
    let sum = cocoa + 978_307_200.0;
    if sum >= 0.0 {
        sum.floor() as i64
    } else {
        sum.ceil() as i64
    }
}

fn kind_oracle(code: i64) -> &'static str {
    match code {
        0 | 7 => "text",
        1 => "image",
        2 => "video",
        3 => "voice",
        4 => "contact",
        5 => "location",
        6 => "system",
        8 => "document",
        14 => "deleted",
        15 => "sticker",
        _ => "other",
    }
}

fn open_ro(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open read only")
}

fn storage(dir: &Path) -> Connection {
    let conn = Connection::open(dir.join("ChatStorage.sqlite")).expect("create storage");
    conn.execute_batch(STORAGE_SQL).expect("storage schema");
    conn
}

fn decode_at(
    conn: &Connection,
    absent: &[&Column],
    contacts: Option<&Path>,
    own_jid: Option<&str>,
) -> SyncBatch {
    decode::decode(conn, absent, contacts, own_jid).expect("decode")
}

fn fixture_batch(
    dir: &TempDir,
    drop_optional: &[&str],
    contacts: bool,
    own_jid: Option<&str>,
) -> SyncBatch {
    let built = build(
        dir.path(),
        &Options {
            messages: 17,
            drop_optional: drop_optional
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let conn = open_ro(&built.chat_storage);
    let absent = schema::check(&conn).expect("schema");
    let contacts = contacts.then_some(built.contacts.as_path());
    decode_at(&conn, &absent, contacts, own_jid)
}

fn column_warning(table: &'static str, name: &'static str) -> String {
    schema::warning(&Column { table, name })
}

fn type_warning(code: i64, count: usize) -> String {
    let noun = if count == 1 { "message" } else { "messages" };
    format!("unknown message type code {code} ({count} {noun})")
}

fn session_warning(code: i64, count: usize) -> String {
    let noun = if count == 1 { "chat" } else { "chats" };
    format!("unknown session type {code} ({count} {noun})")
}

fn skip_warning(count: usize, singular: &str, plural: &str, reason: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("skipped {count} {noun} {reason}")
}

fn assert_address_book_file_skipped(batch: &SyncBatch) {
    assert!(
        batch
            .people
            .iter()
            .all(|item| item.address_book_name.as_deref() != Some("Ana Pérez"))
    );
    assert_eq!(
        batch
            .people
            .iter()
            .find(|item| item.jid == MEMBER)
            .unwrap()
            .address_book_name
            .as_deref(),
        Some("Luis Gómez")
    );
}

fn person(jid: &str, address_book_name: Option<&str>, push_name: Option<&str>) -> SourcePerson {
    SourcePerson {
        jid: jid.to_string(),
        address_book_name: address_book_name.map(str::to_string),
        push_name: push_name.map(str::to_string),
    }
}

fn insert_chat(
    conn: &Connection,
    pk: i64,
    jid: Option<&str>,
    session: Option<i64>,
    partner: Option<&str>,
    archived: Option<i64>,
) {
    conn.execute(
        "INSERT INTO ZWACHATSESSION (Z_PK, ZCONTACTJID, ZSESSIONTYPE, ZPARTNERNAME, ZARCHIVED)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![pk, jid, session, partner, archived],
    )
    .expect("insert chat");
}

#[allow(clippy::too_many_arguments)]
fn insert_message(
    conn: &Connection,
    pk: i64,
    chat: i64,
    text: Option<&str>,
    cocoa: f64,
    from_me: bool,
    from_jid: Option<&str>,
    member: Option<i64>,
    ty: Option<i64>,
    media: Option<i64>,
    push: Option<&str>,
) {
    conn.execute(
        "INSERT INTO ZWAMESSAGE (
            Z_PK, ZCHATSESSION, ZTEXT, ZISFROMME, ZMESSAGEDATE, ZFROMJID,
            ZGROUPMEMBER, ZMESSAGETYPE, ZMEDIAITEM, ZPUSHNAME
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            pk,
            chat,
            text,
            i64::from(from_me),
            cocoa,
            from_jid,
            member,
            ty,
            media,
            push,
        ],
    )
    .expect("insert message");
}

fn write_contacts(path: &Path, rows: &[(&str, Option<&str>)]) {
    let conn = Connection::open(path).expect("create contacts");
    conn.execute_batch("CREATE TABLE ZWAADDRESSBOOKCONTACT (ZWHATSAPPID TEXT, ZFULLNAME TEXT)")
        .expect("contacts schema");
    for (id, name) in rows {
        conn.execute(
            "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID, ZFULLNAME) VALUES (?1, ?2)",
            params![id, name],
        )
        .expect("insert contact");
    }
}

#[test]
fn fixture_decodes_chats_messages_names_media_and_flags() {
    let dir = TempDir::new().expect("temp");
    let batch = fixture_batch(&dir, &[], true, Some(OWN));

    assert_eq!(
        batch.chats,
        vec![
            SourceChat {
                pk: 1,
                jid: CONTACT.to_string(),
                kind: "direct".to_string(),
                partner_name: Some("Ana Pérez".to_string()),
                archived: false,
            },
            SourceChat {
                pk: 2,
                jid: GROUP_JID.to_string(),
                kind: "group".to_string(),
                partner_name: Some("Familia".to_string()),
                archived: false,
            },
            SourceChat {
                pk: 3,
                jid: BROADCAST_JID.to_string(),
                kind: "broadcast".to_string(),
                partner_name: Some("Difusión".to_string()),
                archived: false,
            },
            SourceChat {
                pk: 4,
                jid: ARCHIVED_JID.to_string(),
                kind: "direct".to_string(),
                partner_name: Some("Archivado".to_string()),
                archived: true,
            },
        ]
    );
    assert_eq!(
        batch.messages,
        (1..=17).map(expected_fixture_message).collect::<Vec<_>>()
    );
    assert_eq!(
        batch.people,
        vec![
            person(CONTACT, Some("Ana Pérez"), Some("Anita")),
            person(ORPHAN, None, None),
            person(MEMBER, Some("Luis Gómez"), Some("Luis")),
            person(ARCHIVED_JID, None, None),
        ]
    );
    let contact = batch
        .people
        .iter()
        .find(|item| item.jid == CONTACT)
        .unwrap();
    assert_ne!(contact.address_book_name.as_deref(), Some("Anita"));
    assert_ne!(contact.push_name.as_deref(), Some("Ana Pérez"));
    assert_ne!(contact.address_book_name.as_deref(), Some("15550002222"));
    assert_ne!(contact.push_name.as_deref(), Some("15550002222"));
    let member = batch.people.iter().find(|item| item.jid == MEMBER).unwrap();
    assert_eq!(member.address_book_name.as_deref(), Some("Luis Gómez"));
    assert_eq!(member.push_name.as_deref(), Some("Luis"));
    assert!(batch.people.iter().all(|item| item.jid != GROUP_JID));
    assert!(batch.people.iter().all(|item| item.jid != BROADCAST_JID));
    assert!(batch.people.iter().all(|item| item.jid != OWN));
    assert_eq!(batch.own_jid.as_deref(), Some(OWN));
    assert_eq!(batch.warnings, vec![type_warning(99, 1)]);
    assert!(batch.messages.iter().all(|message| message.kind != "audio"));
    assert!(batch.messages.iter().all(|message| message.kind != "call"));
    for text in ["La reunión es mañana 👍", "texto editado", "hola grupo"] {
        assert!(
            batch.warnings.iter().all(|warning| !warning.contains(text)),
            "{text} leaked into warnings: {:?}",
            batch.warnings
        );
    }
}

fn expected_fixture_message(pk: i64) -> SourceMessage {
    let index = pk - 1;
    let ts = if pk == 1 {
        1_700_000_000
    } else {
        1_700_000_100 + index
    };
    let (chat_pk, sender, outgoing) = match pk {
        12 => (2, Some(MEMBER), false),
        13 => (2, Some(ORPHAN), false),
        16 => (3, None, true),
        7 | 10 | 14 | 17 => (1, None, true),
        1 => (1, Some(CONTACT), false),
        _ => (1, None, false),
    };
    let (media_name, media_size) = match pk {
        2 => (Some("IMG-2026-foto.jpg"), Some(12_345)),
        3 => (Some("VID-2026-clip.mp4"), Some(54_321)),
        4 => (Some("AUD-2026-nota.m4a"), Some(8_192)),
        9 => (Some("DOC-2026-acta.pdf"), Some(20_000)),
        10 => (Some("STK-2026-cara.webp"), Some(4_096)),
        _ => (None, None),
    };
    let text = match pk {
        1 => Some("La reunión es mañana 👍"),
        2 => Some("foto del parque"),
        3 => Some("video"),
        4 => Some("nota de voz"),
        5 => Some("Contacto: Ana Pérez"),
        6 => Some("ubicación"),
        7 => Some("cambió el asunto"),
        8 => Some("https://example.com"),
        9 => Some("acta.pdf"),
        10 => Some("sticker"),
        11 => Some("código raro"),
        12 => Some("hola grupo"),
        13 => Some("sin ficha de miembro"),
        14 => Some("texto editado"),
        15 => None,
        16 => Some("aviso"),
        17 => Some("respuesta"),
        _ => panic!("pk {pk}"),
    };
    let kind = match pk {
        2 => "image",
        3 => "video",
        4 => "voice",
        5 => "contact",
        6 => "location",
        7 => "system",
        9 => "document",
        10 => "sticker",
        11 => "other",
        15 => "deleted",
        _ => "text",
    };
    SourceMessage {
        pk,
        chat_pk,
        ts,
        outgoing,
        sender_jid: sender.map(str::to_string),
        kind: kind.to_string(),
        text: text.map(str::to_string),
        media_name: media_name.map(str::to_string),
        media_size,
        reply_to_pk: (pk == 17).then_some(1),
        stanza_id: (pk == 17).then(|| "stanza-respuesta-1".to_string()),
        source_deleted: pk == 15,
    }
}

#[test]
fn sender_uses_group_member_then_from_jid_only_for_groups() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("group@g.us"),
        Some(1),
        Some("Grupo"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("direct@s.whatsapp.net"),
        Some(0),
        Some("Direct"),
        Some(0),
    );
    insert_chat(
        &conn,
        3,
        Some("cast@broadcast"),
        Some(2),
        Some("Lista"),
        Some(0),
    );
    conn.execute(
        "INSERT INTO ZWAGROUPMEMBER (Z_PK, ZMEMBERJID, ZCONTACTNAME) VALUES (7, ?1, 'Not Address'), (8, 'silent@s.whatsapp.net', 'Quiet')",
        params!["member@s.whatsapp.net"],
    )
    .unwrap();
    insert_message(
        &conn,
        1,
        1,
        None,
        0.0,
        false,
        Some("other@s.whatsapp.net"),
        Some(7),
        Some(0),
        None,
        None,
    );
    insert_message(
        &conn,
        2,
        1,
        None,
        1.0,
        false,
        Some("fallback@s.whatsapp.net"),
        Some(99),
        Some(0),
        None,
        None,
    );
    insert_message(
        &conn,
        3,
        1,
        None,
        2.0,
        false,
        None,
        None,
        Some(0),
        None,
        None,
    );
    insert_message(
        &conn,
        4,
        2,
        None,
        3.0,
        false,
        Some("direct@s.whatsapp.net"),
        Some(7),
        Some(0),
        None,
        None,
    );
    insert_message(
        &conn,
        5,
        3,
        None,
        4.0,
        true,
        Some("cast-from@s.whatsapp.net"),
        Some(7),
        Some(0),
        None,
        None,
    );

    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, None, None);
    let sender = |pk: i64| {
        batch
            .messages
            .iter()
            .find(|message| message.pk == pk)
            .unwrap()
            .sender_jid
            .clone()
    };
    assert_eq!(sender(1).as_deref(), Some("member@s.whatsapp.net"));
    assert_eq!(sender(2).as_deref(), Some("fallback@s.whatsapp.net"));
    assert_eq!(sender(3), None);
    assert_eq!(sender(4).as_deref(), Some("direct@s.whatsapp.net"));
    assert_eq!(sender(5).as_deref(), Some("cast-from@s.whatsapp.net"));
    let member = batch
        .people
        .iter()
        .find(|item| item.jid == "member@s.whatsapp.net")
        .unwrap();
    assert_eq!(member.address_book_name.as_deref(), Some("Not Address"));
    assert_eq!(member.push_name, None);
    let silent = batch
        .people
        .iter()
        .find(|item| item.jid == "silent@s.whatsapp.net")
        .unwrap();
    assert_eq!(silent.address_book_name.as_deref(), Some("Quiet"));
    assert!(
        batch
            .messages
            .iter()
            .all(|message| message.sender_jid.as_deref() != Some("silent@s.whatsapp.net"))
    );
}

#[test]
fn name_sources_stay_on_their_own_fields() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("1555@s.whatsapp.net"),
        Some(0),
        Some("Partner"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("only-push@s.whatsapp.net"),
        Some(0),
        None,
        Some(0),
    );
    insert_chat(
        &conn,
        3,
        Some("bare@s.whatsapp.net"),
        Some(0),
        Some(""),
        Some(0),
    );
    conn.execute(
        "INSERT INTO ZWAPROFILEPUSHNAME (ZJID, ZPUSHNAME) VALUES
         ('1555@s.whatsapp.net', 'Push'), ('only-push@s.whatsapp.net', 'OnlyPush')",
        [],
    )
    .unwrap();
    insert_message(
        &conn,
        1,
        1,
        Some("hola"),
        0.0,
        false,
        Some("1555@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some("MessagePush"),
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    write_contacts(&contacts, &[("1555@s.whatsapp.net", Some("Address"))]);

    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    let named = batch
        .people
        .iter()
        .find(|item| item.jid == "1555@s.whatsapp.net")
        .unwrap();
    assert_eq!(named.address_book_name.as_deref(), Some("Address"));
    assert_eq!(named.push_name.as_deref(), Some("Push"));
    assert_eq!(
        batch
            .chats
            .iter()
            .find(|chat| chat.pk == 1)
            .unwrap()
            .partner_name
            .as_deref(),
        Some("Partner")
    );
    let only_push = batch
        .people
        .iter()
        .find(|item| item.jid == "only-push@s.whatsapp.net")
        .unwrap();
    assert_eq!(only_push.address_book_name, None);
    assert_eq!(only_push.push_name.as_deref(), Some("OnlyPush"));
    let bare = batch
        .people
        .iter()
        .find(|item| item.jid == "bare@s.whatsapp.net")
        .unwrap();
    assert_eq!(bare.address_book_name, None);
    assert_eq!(bare.push_name, None);
    assert_eq!(
        batch
            .chats
            .iter()
            .find(|chat| chat.pk == 3)
            .unwrap()
            .partner_name
            .as_deref(),
        Some("")
    );
    assert!(
        batch
            .warnings
            .iter()
            .all(|warning| !warning.contains("hola"))
    );
    assert!(
        batch
            .warnings
            .iter()
            .all(|warning| !warning.contains("MessagePush"))
    );
}

#[test]
fn missing_profile_push_falls_back_to_the_message_push_name() {
    let dir = TempDir::new().expect("temp");
    let built = build(
        dir.path(),
        &Options {
            messages: 17,
            drop_optional: vec![
                "ZWAPROFILEPUSHNAME.ZJID".to_string(),
                "ZWAPROFILEPUSHNAME.ZPUSHNAME".to_string(),
            ],
            drop_required: None,
        },
    )
    .unwrap();
    let writer = Connection::open(&built.chat_storage).unwrap();
    writer
        .execute(
            "UPDATE ZWAMESSAGE SET ZPUSHNAME = 'OtherPush' WHERE Z_PK = 1",
            [],
        )
        .unwrap();
    drop(writer);
    let conn = open_ro(&built.chat_storage);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&built.contacts), None);
    let contact = batch
        .people
        .iter()
        .find(|item| item.jid == CONTACT)
        .unwrap();
    assert_eq!(contact.address_book_name.as_deref(), Some("Ana Pérez"));
    assert_eq!(contact.push_name.as_deref(), Some("OtherPush"));
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAPROFILEPUSHNAME", "ZJID"))
    );
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAPROFILEPUSHNAME", "ZPUSHNAME"))
    );
}

#[test]
fn duplicate_names_prefer_a_non_empty_byte_wise_minimum() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("dup@s.whatsapp.net"),
        Some(0),
        Some("Partner"),
        Some(0),
    );
    conn.execute(
        "INSERT INTO ZWAPROFILEPUSHNAME (ZJID, ZPUSHNAME) VALUES
         ('dup@s.whatsapp.net', 'm'),
         ('dup@s.whatsapp.net', 'A'),
         ('dup@s.whatsapp.net', '')",
        [],
    )
    .unwrap();
    let contacts = dir.path().join("ContactsV2.sqlite");
    let book = Connection::open(&contacts).unwrap();
    book.execute_batch("CREATE TABLE ZWAADDRESSBOOKCONTACT (ZWHATSAPPID TEXT, ZFULLNAME TEXT)")
        .unwrap();
    for name in ["", "a", "B"] {
        book.execute(
            "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID, ZFULLNAME) VALUES ('dup@s.whatsapp.net', ?1)",
            params![name],
        )
        .unwrap();
    }
    drop(book);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    let dup = batch
        .people
        .iter()
        .find(|item| item.jid == "dup@s.whatsapp.net")
        .unwrap();
    assert_eq!(dup.address_book_name.as_deref(), Some("B"));
    assert_eq!(dup.push_name.as_deref(), Some("A"));
}

#[test]
fn media_metadata_is_basename_and_size_not_title() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
    let rows = [
        (
            1_i64,
            Some("Media/WhatsApp Images/IMG-2026-foto.jpg"),
            Some(12_345_i64),
            "foto",
            Some("foto del parque"),
        ),
        (2, Some("only.jpg"), Some(0), "not-only", Some("plain")),
        (3, Some("dir/sub/"), None, "sub-title", Some("trail")),
        (4, None, Some(9), "title-only.jpg", Some("no-path")),
        (5, Some(".."), Some(1), "dots", Some("dotdot")),
        (6, Some(""), Some(2), "empty", Some("blank")),
    ];
    for (pk, path, size, title, text) in rows {
        conn.execute(
            "INSERT INTO ZWAMEDIAITEM (Z_PK, ZTITLE, ZMEDIALOCALPATH, ZFILESIZE) VALUES (?1, ?2, ?3, ?4)",
            params![pk, title, path, size],
        )
        .unwrap();
        insert_message(
            &conn,
            pk,
            1,
            text,
            pk as f64,
            false,
            None,
            None,
            Some(1),
            Some(pk),
            None,
        );
    }
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, None, None);
    let got = |pk: i64| {
        let message = batch
            .messages
            .iter()
            .find(|message| message.pk == pk)
            .unwrap();
        (
            message.media_name.as_deref(),
            message.media_size,
            message.text.as_deref(),
            message.kind.as_str(),
        )
    };
    assert_eq!(
        got(1),
        (
            Some("IMG-2026-foto.jpg"),
            Some(12_345),
            Some("foto del parque"),
            "image"
        )
    );
    assert_eq!(got(2), (Some("only.jpg"), Some(0), Some("plain"), "image"));
    assert_eq!(got(3), (Some("sub"), None, Some("trail"), "image"));
    assert_eq!(got(4), (None, Some(9), Some("no-path"), "image"));
    assert_eq!(got(5), (None, Some(1), Some("dotdot"), "image"));
    assert_eq!(got(6), (None, Some(2), Some("blank"), "image"));
    assert!(batch.messages.iter().all(|message| {
        message
            .media_name
            .as_deref()
            .map(|name| !name.contains('/'))
            .unwrap_or(true)
    }));
}

#[test]
fn deleted_row_keeps_text_and_null_date_is_omitted() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
    insert_message(
        &conn,
        1,
        1,
        Some("kept secret"),
        10.0,
        false,
        Some(CONTACT),
        None,
        Some(14),
        None,
        None,
    );
    conn.execute(
        "INSERT INTO ZWAMESSAGE (Z_PK, ZCHATSESSION, ZTEXT, ZISFROMME, ZMESSAGEDATE, ZMESSAGETYPE)
         VALUES (2, 1, 'undated', 0, NULL, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ZWAMESSAGE (Z_PK, ZCHATSESSION, ZTEXT, ZISFROMME, ZMESSAGEDATE, ZMESSAGETYPE)
         VALUES (4, NULL, 'no-chat-body', 0, 12, 0)",
        [],
    )
    .unwrap();
    insert_chat(&conn, 8, None, Some(0), Some("nameless"), Some(0));
    insert_chat(
        &conn,
        9,
        Some("notype@s.whatsapp.net"),
        None,
        Some("Typeless"),
        Some(0),
    );
    insert_message(
        &conn,
        3,
        1,
        Some("later"),
        11.5,
        true,
        None,
        None,
        Some(0),
        None,
        None,
    );
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, None, Some(""));
    assert_eq!(batch.messages.len(), 2);
    assert_eq!(batch.messages[0].pk, 1);
    assert_eq!(batch.messages[0].kind, "deleted");
    assert!(batch.messages[0].source_deleted);
    assert_eq!(batch.messages[0].text.as_deref(), Some("kept secret"));
    assert_eq!(batch.messages[1].pk, 3);
    assert!(!batch.messages[1].source_deleted);
    assert_eq!(batch.messages[1].ts, unix_oracle(11.5));
    assert_eq!(batch.chats.len(), 1);
    assert_eq!(batch.own_jid.as_deref(), Some(""));
    assert_eq!(
        batch.warnings,
        vec![
            column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"),
            column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"),
            skip_warning(1, "chat", "chats", "without a JID"),
            skip_warning(1, "chat", "chats", "without a session type"),
            skip_warning(1, "message", "messages", "without a chat"),
            skip_warning(1, "message", "messages", "without a date"),
        ]
    );
    for text in [
        "kept secret",
        "undated",
        "no-chat-body",
        "nameless",
        "notype@s.whatsapp.net",
    ] {
        assert!(
            batch.warnings.iter().all(|warning| !warning.contains(text)),
            "{text} leaked into {:?}",
            batch.warnings
        );
    }
}

#[test]
fn cocoa_times_truncate_toward_zero() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
    let epoch = 978_307_200.0;
    let samples = [0.0, 0.5, 1.9, -1.9, -epoch - 0.5, -epoch - 1.5];
    for (index, cocoa) in samples.iter().copied().enumerate() {
        let pk = index as i64 + 1;
        insert_message(
            &conn,
            pk,
            1,
            Some("t"),
            cocoa,
            false,
            None,
            None,
            Some(0),
            None,
            None,
        );
    }
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, None, None);
    for (message, cocoa) in batch.messages.iter().zip(samples) {
        assert_eq!(message.ts, unix_oracle(cocoa), "cocoa {cocoa}");
    }
}

#[test]
fn missing_optional_columns_become_null_and_warnings() {
    let dir = TempDir::new().expect("temp");
    let batch = fixture_batch(
        &dir,
        &[
            "ZWAMESSAGE.ZMESSAGETYPE",
            "ZWAMESSAGE.ZGROUPMEMBER",
            "ZWAMESSAGE.ZFROMJID",
            "ZWACHATSESSION.ZARCHIVED",
            "ZWAMEDIAITEM.ZMEDIALOCALPATH",
            "ZWAMEDIAITEM.ZFILESIZE",
        ],
        true,
        None,
    );
    assert!(batch.messages.iter().all(|message| message.kind == "other"));
    assert!(batch.messages.iter().all(|message| !message.source_deleted));
    assert!(
        batch
            .messages
            .iter()
            .all(|message| message.sender_jid.is_none())
    );
    assert!(
        batch
            .messages
            .iter()
            .all(|message| message.media_name.is_none())
    );
    assert!(
        batch
            .messages
            .iter()
            .all(|message| message.media_size.is_none())
    );
    assert!(batch.chats.iter().all(|chat| !chat.archived));
    assert!(
        batch
            .warnings
            .iter()
            .all(|warning| !warning.starts_with("unknown message type code"))
    );
    for (table, name) in [
        ("ZWAMESSAGE", "ZFROMJID"),
        ("ZWAMESSAGE", "ZGROUPMEMBER"),
        ("ZWAMESSAGE", "ZMESSAGETYPE"),
        ("ZWACHATSESSION", "ZARCHIVED"),
        ("ZWAMEDIAITEM", "ZFILESIZE"),
        ("ZWAMEDIAITEM", "ZMEDIALOCALPATH"),
    ] {
        assert!(
            batch.warnings.contains(&column_warning(table, name)),
            "missing {table}.{name} in {:?}",
            batch.warnings
        );
    }
    assert_eq!(batch.own_jid, None);
}

#[test]
fn absent_list_is_trusted_and_matched_without_ascii_case() {
    let dir = TempDir::new().expect("temp");
    let built = build(
        dir.path(),
        &Options {
            messages: 17,
            drop_optional: vec!["ZWAMESSAGE.ZFROMJID".to_string()],
            drop_required: None,
        },
    )
    .unwrap();
    let conn = open_ro(&built.chat_storage);
    let error = decode::decode(&conn, &[], Some(built.contacts.as_path()), None);
    assert!(
        error.is_err(),
        "a missing column not listed as absent must fail the select"
    );

    let present_root = dir.path().join("present");
    let present = build(
        &present_root,
        &Options {
            messages: 17,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .unwrap();
    let conn = open_ro(&present.chat_storage);
    let checked = schema::check(&conn).unwrap();
    assert!(checked.is_empty());
    static FROM_LOWER: Column = Column {
        table: "zwamessage",
        name: "zfromjid",
    };
    static MEMBER_LOWER: Column = Column {
        table: "ZWAGROUPMEMBER",
        name: "zmemberjid",
    };
    let batch = decode_at(
        &conn,
        &[&FROM_LOWER, &MEMBER_LOWER],
        Some(present.contacts.as_path()),
        None,
    );
    let sender = |pk: i64| {
        batch
            .messages
            .iter()
            .find(|message| message.pk == pk)
            .unwrap()
            .sender_jid
            .clone()
    };
    assert_eq!(sender(1), None);
    assert_eq!(sender(12), None);
    assert_eq!(sender(13), None);
    assert!(batch.warnings.contains(&schema::warning(&FROM_LOWER)));
    assert!(batch.warnings.contains(&schema::warning(&MEMBER_LOWER)));
}

#[test]
fn contacts_problems_skip_address_book_names_without_creating_a_file() {
    let dir = TempDir::new().expect("temp");
    let none = fixture_batch(&dir, &[], false, None);
    assert!(
        none.people
            .iter()
            .all(|item| item.address_book_name.as_deref() != Some("Ana Pérez"))
    );
    assert_eq!(
        none.people
            .iter()
            .find(|item| item.jid == MEMBER)
            .unwrap()
            .address_book_name
            .as_deref(),
        Some("Luis Gómez")
    );
    assert_eq!(
        none.people
            .iter()
            .find(|item| item.jid == CONTACT)
            .unwrap()
            .push_name
            .as_deref(),
        Some("Anita")
    );
    assert_eq!(
        none.warnings,
        vec![
            column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"),
            column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"),
            type_warning(99, 1),
        ]
    );

    let missing = dir.path().join("no-such-contacts.sqlite");
    assert!(!missing.exists());
    let source_root = dir.path().join("src");
    let built = build(
        &source_root,
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .unwrap();
    let conn = open_ro(&built.chat_storage);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&missing), None);
    assert!(!missing.exists());
    assert_address_book_file_skipped(&batch);
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"))
    );
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"))
    );

    let garbage = dir.path().join("garbage.sqlite");
    std::fs::write(&garbage, b"not a database").unwrap();
    let batch = decode_at(&conn, &absent, Some(&garbage), None);
    assert_address_book_file_skipped(&batch);
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"))
    );
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"))
    );

    let odd = dir.path().join("odd.sqlite");
    let odd_conn = Connection::open(&odd).unwrap();
    odd_conn
        .execute_batch("CREATE TABLE OTHER (ID INTEGER)")
        .unwrap();
    drop(odd_conn);
    let batch = decode_at(&conn, &absent, Some(&odd), None);
    assert_address_book_file_skipped(&batch);
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"))
    );
}

#[test]
fn contacts_columns_match_ascii_case_and_a_missing_name_is_null() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("lower@s.whatsapp.net"),
        Some(0),
        Some("Partner"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("id-only@s.whatsapp.net"),
        Some(0),
        Some("Id"),
        Some(0),
    );
    let lower = dir.path().join("lower.sqlite");
    let book = Connection::open(&lower).unwrap();
    book.execute_batch("CREATE TABLE zwaaddressbookcontact (zwhatsappid TEXT, zfullname TEXT)")
        .unwrap();
    book.execute(
        "INSERT INTO zwaaddressbookcontact (zwhatsappid, zfullname) VALUES ('lower@s.whatsapp.net', 'From Lower')",
        [],
    )
    .unwrap();
    drop(book);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&lower), None);
    let named = batch
        .people
        .iter()
        .find(|item| item.jid == "lower@s.whatsapp.net")
        .unwrap();
    assert_eq!(named.address_book_name.as_deref(), Some("From Lower"));
    assert!(
        !batch
            .warnings
            .iter()
            .any(|warning| warning.contains("ZWAADDRESSBOOKCONTACT"))
    );

    let partial = dir.path().join("partial.sqlite");
    let book = Connection::open(&partial).unwrap();
    book.execute_batch("CREATE TABLE ZWAADDRESSBOOKCONTACT (ZWHATSAPPID TEXT)")
        .unwrap();
    book.execute(
        "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID) VALUES ('id-only@s.whatsapp.net')",
        [],
    )
    .unwrap();
    drop(book);
    let batch = decode_at(&conn, &absent, Some(&partial), None);
    let id_only = batch
        .people
        .iter()
        .find(|item| item.jid == "id-only@s.whatsapp.net")
        .unwrap();
    assert_eq!(id_only.address_book_name, None);
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"))
    );
    assert!(
        !batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"))
    );
}

#[test]
fn rows_and_warnings_use_byte_and_numeric_order() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        5,
        Some("a@s.whatsapp.net"),
        Some(0),
        Some("alpha"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("B@s.whatsapp.net"),
        Some(0),
        Some("zeta"),
        Some(1),
    );
    insert_chat(&conn, 9, Some("gone@g.us"), Some(30), Some("nope"), Some(0));
    insert_chat(&conn, 8, Some("also@g.us"), Some(4), Some("nope"), Some(0));
    insert_chat(
        &conn,
        7,
        Some("null-type@s.whatsapp.net"),
        None,
        Some("Null"),
        Some(0),
    );
    insert_message(
        &conn,
        9,
        5,
        Some("late-pk"),
        1.0,
        false,
        Some("a@s.whatsapp.net"),
        None,
        Some(100),
        None,
        None,
    );
    insert_message(
        &conn,
        2,
        2,
        Some("early-pk"),
        50.0,
        false,
        Some("B@s.whatsapp.net"),
        None,
        Some(-3),
        None,
        None,
    );
    insert_message(
        &conn,
        4,
        5,
        Some("mid"),
        3.0,
        true,
        None,
        None,
        Some(20),
        None,
        None,
    );
    insert_message(
        &conn,
        3,
        9,
        Some("skipped-chat"),
        4.0,
        false,
        None,
        None,
        Some(0),
        None,
        None,
    );

    static ARCHIVED: Column = Column {
        table: "ZWACHATSESSION",
        name: "ZARCHIVED",
    };
    static PUSH: Column = Column {
        table: "ZWAMESSAGE",
        name: "ZPUSHNAME",
    };
    let batch = decode_at(&conn, &[&PUSH, &ARCHIVED, &ARCHIVED], None, None);

    assert_eq!(
        batch.chats.iter().map(|chat| chat.pk).collect::<Vec<_>>(),
        vec![2, 5]
    );
    assert_eq!(batch.chats[0].partner_name.as_deref(), Some("zeta"));
    assert_eq!(batch.chats[1].partner_name.as_deref(), Some("alpha"));
    assert!(batch.chats.iter().all(|chat| !chat.archived));
    assert_eq!(
        batch
            .messages
            .iter()
            .map(|message| message.pk)
            .collect::<Vec<_>>(),
        vec![2, 3, 4, 9]
    );
    assert!(batch.messages[0].ts > batch.messages[1].ts);
    assert_eq!(
        batch
            .people
            .iter()
            .map(|item| item.jid.as_str())
            .collect::<Vec<_>>(),
        vec!["B@s.whatsapp.net", "a@s.whatsapp.net"]
    );
    assert_eq!(
        batch.warnings,
        vec![
            column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"),
            column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"),
            column_warning("ZWACHATSESSION", "ZARCHIVED"),
            column_warning("ZWAMESSAGE", "ZPUSHNAME"),
            skip_warning(1, "chat", "chats", "without a session type"),
            session_warning(4, 1),
            session_warning(30, 1),
            type_warning(-3, 1),
            type_warning(20, 1),
            type_warning(100, 1),
        ]
    );
}

#[test]
fn reply_and_stanza_round_trip() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
    conn.execute(
        "INSERT INTO ZWAMESSAGE (
            Z_PK, ZCHATSESSION, ZTEXT, ZISFROMME, ZMESSAGEDATE, ZMESSAGETYPE, ZPARENTMESSAGE, ZSTANZAID
         ) VALUES (4, 1, 'reply body', 1, 8, 7, 1, 'stanza-9')",
        [],
    )
    .unwrap();
    let contacts = dir.path().join("ContactsV2.sqlite");
    write_contacts(&contacts, &[]);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), Some(OWN));
    let message = &batch.messages[0];
    assert_eq!(message.kind, "text");
    assert_eq!(message.reply_to_pk, Some(1));
    assert_eq!(message.stanza_id.as_deref(), Some("stanza-9"));
    assert!(message.outgoing);
    assert_eq!(message.text.as_deref(), Some("reply body"));
    assert_eq!(batch.own_jid.as_deref(), Some(OWN));
    assert!(batch.warnings.is_empty());
}

#[test]
fn integer_contact_name_skips_that_row_only() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("skip@s.whatsapp.net"),
        Some(0),
        Some("Skip"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("keep@s.whatsapp.net"),
        Some(0),
        Some("Keep"),
        Some(0),
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    let book = Connection::open(&contacts).unwrap();
    book.execute_batch("CREATE TABLE ZWAADDRESSBOOKCONTACT (ZWHATSAPPID TEXT, ZFULLNAME)")
        .unwrap();
    book.execute(
        "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID, ZFULLNAME) VALUES ('skip@s.whatsapp.net', 42)",
        [],
    )
    .unwrap();
    book.execute(
        "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID, ZFULLNAME) VALUES ('keep@s.whatsapp.net', 'Kept')",
        [],
    )
    .unwrap();
    drop(book);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    assert_eq!(
        batch
            .people
            .iter()
            .find(|item| item.jid == "skip@s.whatsapp.net")
            .unwrap()
            .address_book_name,
        None
    );
    assert_eq!(
        batch
            .people
            .iter()
            .find(|item| item.jid == "keep@s.whatsapp.net")
            .unwrap()
            .address_book_name
            .as_deref(),
        Some("Kept")
    );
    assert!(
        batch
            .warnings
            .iter()
            .all(|warning| !warning.contains("ZWAADDRESSBOOKCONTACT"))
    );
}

#[test]
fn corrupt_contacts_page_drops_every_address_book_name() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("u10@s.whatsapp.net"),
        Some(0),
        Some("Ten"),
        Some(0),
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    let book = Connection::open(&contacts).unwrap();
    book.execute_batch("CREATE TABLE ZWAADDRESSBOOKCONTACT (ZWHATSAPPID TEXT, ZFULLNAME TEXT)")
        .unwrap();
    let tx = book.unchecked_transaction().unwrap();
    for index in 0..4_000 {
        tx.execute(
            "INSERT INTO ZWAADDRESSBOOKCONTACT (ZWHATSAPPID, ZFULLNAME) VALUES (?1, ?2)",
            params![format!("u{index}@s.whatsapp.net"), format!("Name {index}")],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(book);
    let mut bytes = std::fs::read(&contacts).unwrap();
    let page_size = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    let pages = bytes.len() / page_size;
    assert!(pages >= 3, "contacts file has {pages} pages");
    let middle = pages / 2 * page_size;
    bytes[middle..middle + page_size].fill(0xFF);
    std::fs::write(&contacts, &bytes).unwrap();

    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    assert!(
        batch
            .people
            .iter()
            .all(|item| item.address_book_name.is_none())
    );
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"))
    );
    assert!(
        batch
            .warnings
            .contains(&column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"))
    );
    assert!(
        batch
            .warnings
            .iter()
            .all(|warning| !warning.contains("Name "))
    );
}

#[test]
fn primary_name_wins_and_fallbacks_use_member_name_and_latest_push() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("both@s.whatsapp.net"),
        Some(0),
        Some("Partner"),
        Some(0),
    );
    insert_chat(
        &conn,
        2,
        Some("group@g.us"),
        Some(1),
        Some("Grupo"),
        Some(0),
    );
    conn.execute(
        "INSERT INTO ZWAGROUPMEMBER (Z_PK, ZMEMBERJID, ZCONTACTNAME) VALUES
         (1, 'both@s.whatsapp.net', 'GroupName'),
         (2, 'only-member@s.whatsapp.net', 'OnlyGroup'),
         (3, 'blank-member@s.whatsapp.net', '')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ZWAPROFILEPUSHNAME (ZJID, ZPUSHNAME) VALUES ('both@s.whatsapp.net', 'Profile')",
        [],
    )
    .unwrap();
    insert_message(
        &conn,
        1,
        1,
        Some("a"),
        1.0,
        false,
        Some("both@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some("early"),
    );
    insert_message(
        &conn,
        4,
        1,
        Some("b"),
        2.0,
        false,
        Some("both@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some("later"),
    );
    insert_message(
        &conn,
        2,
        1,
        Some("c"),
        3.0,
        false,
        Some("msg-only@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some("low"),
    );
    insert_message(
        &conn,
        5,
        1,
        Some("d"),
        4.0,
        false,
        Some("msg-only@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some("high"),
    );
    insert_message(
        &conn,
        6,
        1,
        Some("e"),
        5.0,
        false,
        Some("msg-only@s.whatsapp.net"),
        None,
        Some(0),
        None,
        Some(""),
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    write_contacts(&contacts, &[("both@s.whatsapp.net", Some("Book"))]);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    let both = batch
        .people
        .iter()
        .find(|item| item.jid == "both@s.whatsapp.net")
        .unwrap();
    assert_eq!(both.address_book_name.as_deref(), Some("Book"));
    assert_eq!(both.push_name.as_deref(), Some("Profile"));
    let only = batch
        .people
        .iter()
        .find(|item| item.jid == "only-member@s.whatsapp.net")
        .unwrap();
    assert_eq!(only.address_book_name.as_deref(), Some("OnlyGroup"));
    assert_eq!(only.push_name, None);
    let blank = batch
        .people
        .iter()
        .find(|item| item.jid == "blank-member@s.whatsapp.net")
        .unwrap();
    assert_eq!(blank.address_book_name, None);
    let msg_only = batch
        .people
        .iter()
        .find(|item| item.jid == "msg-only@s.whatsapp.net")
        .unwrap();
    assert_eq!(msg_only.push_name.as_deref(), Some("high"));
    assert_eq!(msg_only.address_book_name, None);
}

#[test]
fn unknown_codes_include_how_many_rows_used_them() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
    insert_chat(&conn, 2, Some("odd@g.us"), Some(8), Some("Odd"), Some(0));
    insert_chat(&conn, 3, Some("a@g.us"), Some(9), Some("A"), Some(0));
    insert_chat(&conn, 4, Some("b@g.us"), Some(9), Some("B"), Some(0));
    for pk in [1_i64, 2, 3] {
        insert_message(
            &conn,
            pk,
            1,
            Some("x"),
            pk as f64,
            false,
            None,
            None,
            Some(99),
            None,
            None,
        );
    }
    insert_message(
        &conn,
        4,
        1,
        Some("y"),
        4.0,
        false,
        None,
        None,
        Some(50),
        None,
        None,
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    write_contacts(&contacts, &[]);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    assert_eq!(
        batch.warnings,
        vec![
            session_warning(8, 1),
            session_warning(9, 2),
            type_warning(50, 1),
            type_warning(99, 3),
        ]
    );
}

proptest! {
    #![proptest_config(proptest_config())]
    #[test]
    fn kinds_times_and_unknown_counts_follow_an_independent_oracle(
        c0 in any::<i64>(),
        c1 in any::<i64>(),
        c2 in any::<i64>(),
        c3 in any::<i64>(),
        whole in -1_000_000_000_000i64..1_000_000_000_000i64,
        millis in 0i32..1000,
    ) {
        let dir = TempDir::new().unwrap();
        let conn = storage(dir.path());
        insert_chat(&conn, 1, Some("p@s.whatsapp.net"), Some(0), Some("P"), Some(0));
        let cocoa0 = whole as f64 + f64::from(millis) / 1000.0;
        let codes = [c0, c0, c1, c2, c3];
        for (index, code) in codes.iter().copied().enumerate() {
            let pk = index as i64 + 1;
            let cocoa = cocoa0 + index as f64;
            insert_message(
                &conn,
                pk,
                1,
                Some(&format!("body{index}")),
                cocoa,
                index.is_multiple_of(2),
                None,
                None,
                Some(code),
                None,
                None,
            );
        }
        let batch = decode_at(&conn, &[], None, None);
        prop_assert_eq!(batch.messages.len(), codes.len());
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        for (index, (message, code)) in batch.messages.iter().zip(codes).enumerate() {
            let kind = kind_oracle(code);
            prop_assert_eq!(&message.kind, kind);
            prop_assert_ne!(&message.kind, "audio");
            prop_assert_ne!(&message.kind, "call");
            prop_assert_eq!(message.source_deleted, kind == "deleted");
            prop_assert_eq!(message.ts, unix_oracle(cocoa0 + index as f64));
            prop_assert_eq!(message.outgoing, index.is_multiple_of(2));
            let text = format!("body{index}");
            prop_assert_eq!(message.text.as_deref(), Some(text.as_str()));
            if kind == "other" {
                *counts.entry(code).or_default() += 1;
            }
        }
        let mut expected = vec![
            column_warning("ZWAADDRESSBOOKCONTACT", "ZFULLNAME"),
            column_warning("ZWAADDRESSBOOKCONTACT", "ZWHATSAPPID"),
        ];
        for (code, count) in counts {
            expected.push(type_warning(code, count));
        }
        let warnings = batch.warnings.clone();
        prop_assert_eq!(warnings.clone(), expected);
        for index in 0..codes.len() {
            let text = format!("body{index}");
            prop_assert!(warnings.iter().all(|warning| !warning.contains(&text)));
        }
    }

    #[test]
    fn media_name_is_the_last_generated_segment(
        dir_name in "[a-z0-9]{1,8}",
        nested in "[a-z0-9]{1,8}",
        stem in "[a-z0-9]{1,8}",
        ext in "[a-z]{1,4}",
        size in any::<i64>(),
    ) {
        let dir = TempDir::new().unwrap();
        let conn = storage(dir.path());
        insert_chat(&conn, 1, Some(CONTACT), Some(0), Some("Ana"), Some(0));
        let file = format!("{stem}.{ext}");
        let path = format!("{dir_name}/{nested}/{file}");
        conn.execute(
            "INSERT INTO ZWAMEDIAITEM (Z_PK, ZTITLE, ZMEDIALOCALPATH, ZFILESIZE) VALUES (1, 'TITLE', ?1, ?2)",
            params![path, size],
        )
        .unwrap();
        insert_message(&conn, 1, 1, Some(&format!("{stem}-caption")), 0.0, false, None, None, Some(1), Some(1), None);
        let batch = decode_at(&conn, &[], None, None);
        let message = &batch.messages[0];
        prop_assert_eq!(message.media_name.as_deref(), Some(file.as_str()));
        prop_assert_eq!(message.media_size, Some(size));
        prop_assert_ne!(message.media_name.as_deref(), Some("TITLE"));
        prop_assert!(!message.media_name.as_deref().unwrap().contains('/'));
        let caption = format!("{stem}-caption");
        prop_assert!(batch.warnings.iter().all(|warning| !warning.contains(&caption)));
    }
}

#[test]
fn empty_primary_names_fall_back_like_absent_ones() {
    let dir = TempDir::new().expect("temp");
    let conn = storage(dir.path());
    insert_chat(
        &conn,
        1,
        Some("group@g.us"),
        Some(1),
        Some("Grupo"),
        Some(0),
    );
    conn.execute(
        "INSERT INTO ZWAGROUPMEMBER (Z_PK, ZMEMBERJID, ZCONTACTNAME) VALUES
         (1, 'blank@s.whatsapp.net', 'MemberName')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ZWAPROFILEPUSHNAME (ZJID, ZPUSHNAME) VALUES ('blank@s.whatsapp.net', '')",
        [],
    )
    .unwrap();
    insert_message(
        &conn,
        1,
        1,
        Some("hola"),
        1.0,
        false,
        Some("blank@s.whatsapp.net"),
        Some(1),
        Some(0),
        None,
        Some("MessagePush"),
    );
    let contacts = dir.path().join("ContactsV2.sqlite");
    write_contacts(&contacts, &[("blank@s.whatsapp.net", Some(""))]);
    let absent = schema::check(&conn).unwrap();
    let batch = decode_at(&conn, &absent, Some(&contacts), None);
    let blank = batch
        .people
        .iter()
        .find(|item| item.jid == "blank@s.whatsapp.net")
        .unwrap();
    assert_eq!(blank.address_book_name.as_deref(), Some("MemberName"));
    assert_eq!(blank.push_name.as_deref(), Some("MessagePush"));
}
