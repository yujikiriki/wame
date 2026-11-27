mod support;

use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use support::fixture::{
    NewMessage, Options, build, delete_for_everyone, delete_for_me, edit_message, insert_message,
    open_writer,
};
use tempfile::TempDir;

const COCOA_UNIX_OFFSET: f64 = 978_307_200.0;
const ANCHOR_UNIX: f64 = 1_700_000_000.5;
const SPANISH_EMOJI: &str = "La reunión es mañana 👍";
const EDITED_TEXT: &str = "texto editado";
const GROUP_WITH_MEMBER: &str = "hola grupo";
const GROUP_WITHOUT_MEMBER: &str = "sin ficha de miembro";
const MEDIA_CAPTION: &str = "foto del parque";
const MEDIA_PATH: &str = "IMG-2026-foto.jpg";
const MEDIA_TITLE: &str = "foto";
const MEDIA_SIZE: i64 = 12_345;
const MEMBER_JID: &str = "15550004444@s.whatsapp.net";
const MEMBER_NAME: &str = "Luis Gómez";
const ORPHAN_JID: &str = "15550003333@s.whatsapp.net";
const OWN_JID: &str = "15550001111@s.whatsapp.net";
const CONTACT_JID: &str = "15550002222@s.whatsapp.net";
const CONTACT_NAME: &str = "Ana Pérez";
const KNOWN_TYPE_CODES: [i64; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 14, 15];

#[test]
fn thousand_messages_open_in_wal_mode() {
    let shared = thousand();
    let conn = open_ro(&shared.fixture.chat_storage);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode");
    assert_eq!(mode, "wal");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    assert_eq!(count, 1000);
    assert!(shared.fixture.contacts.is_file());
    assert!(shared.fixture.preferences.is_file());
    let root = shared.fixture.root.as_path();
    assert_eq!(shared.fixture.chat_storage.parent(), Some(root));
    assert_eq!(shared.fixture.contacts.parent(), Some(root));
    assert_eq!(shared.fixture.preferences.parent(), Some(root));
    let _contacts = open_ro(&shared.fixture.contacts);
}

#[test]
fn source_tables_match_the_data_model() {
    let shared = thousand();
    let chat = open_ro(&shared.fixture.chat_storage);
    let mut tables = strings(
        &chat,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    );
    tables.retain(|name| name != "sqlite_sequence");
    assert_eq!(
        tables,
        vec![
            "ZWACHATSESSION".to_string(),
            "ZWAGROUPMEMBER".to_string(),
            "ZWAMEDIAITEM".to_string(),
            "ZWAMESSAGE".to_string(),
            "ZWAPROFILEPUSHNAME".to_string(),
        ]
    );
    let contacts = open_ro(&shared.fixture.contacts);
    let contact_tables = strings(
        &contacts,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    );
    assert_eq!(contact_tables, vec!["ZWAADDRESSBOOKCONTACT".to_string()]);
}

#[test]
fn direct_group_and_broadcast_chats_are_present() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let mut kinds = ints(&conn, "SELECT DISTINCT ZSESSIONTYPE FROM ZWACHATSESSION");
    kinds.sort_unstable();
    assert_eq!(kinds, vec![0, 1, 2]);
    let mut archived = ints(&conn, "SELECT DISTINCT ZARCHIVED FROM ZWACHATSESSION");
    archived.sort_unstable();
    assert_eq!(archived, vec![0, 1]);
    let mut directions = ints(&conn, "SELECT DISTINCT ZISFROMME FROM ZWAMESSAGE");
    directions.sort_unstable();
    assert_eq!(directions, vec![0, 1]);
}

#[test]
fn one_group_message_has_no_member_record() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let members: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAGROUPMEMBER", [], |row| row.get(0))
        .expect("members");
    assert!(members >= 1, "expected a group member row");
    let linked: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE m
             JOIN ZWACHATSESSION c ON c.Z_PK = m.ZCHATSESSION
             JOIN ZWAGROUPMEMBER g ON g.Z_PK = m.ZGROUPMEMBER
             WHERE c.ZSESSIONTYPE = 1 AND m.ZTEXT = ?1",
            [GROUP_WITH_MEMBER],
            |row| row.get(0),
        )
        .expect("linked group message");
    assert_eq!(linked, 1);
    let member: (String, String) = conn
        .query_row(
            "SELECT g.ZMEMBERJID, g.ZCONTACTNAME
             FROM ZWAMESSAGE m
             JOIN ZWAGROUPMEMBER g ON g.Z_PK = m.ZGROUPMEMBER
             WHERE m.ZTEXT = ?1",
            [GROUP_WITH_MEMBER],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("member record");
    assert_eq!(member, (MEMBER_JID.to_string(), MEMBER_NAME.to_string()));
    let orphan: (Option<i64>, String, i64) = conn
        .query_row(
            "SELECT m.ZGROUPMEMBER, m.ZFROMJID, c.ZSESSIONTYPE
             FROM ZWAMESSAGE m
             JOIN ZWACHATSESSION c ON c.Z_PK = m.ZCHATSESSION
             WHERE m.ZTEXT = ?1",
            [GROUP_WITHOUT_MEMBER],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("group message without a member");
    assert_eq!(orphan, (None, ORPHAN_JID.to_string(), 1));
}

#[test]
fn media_items_are_linked_from_messages() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let media: (String, i64, String) = conn
        .query_row(
            "SELECT i.ZMEDIALOCALPATH, i.ZFILESIZE, i.ZTITLE
             FROM ZWAMESSAGE m
             JOIN ZWAMEDIAITEM i ON i.Z_PK = m.ZMEDIAITEM
             WHERE m.ZTEXT = ?1",
            [MEDIA_CAPTION],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("linked media item");
    assert_eq!(
        media,
        (MEDIA_PATH.to_string(), MEDIA_SIZE, MEDIA_TITLE.to_string())
    );
}

#[test]
fn seed_includes_an_edit_and_a_deletion() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let edited: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE WHERE ZTEXT = ?1 AND ZMESSAGETYPE = 0",
            [EDITED_TEXT],
            |row| row.get(0),
        )
        .expect("edited text");
    assert_eq!(edited, 1);
    let deleted: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE WHERE ZMESSAGETYPE = 14 AND ZTEXT IS NULL",
            [],
            |row| row.get(0),
        )
        .expect("deleted for everyone");
    assert_eq!(deleted, 1);
}

#[test]
fn every_type_code_including_an_unknown_one() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let mut codes = ints(&conn, "SELECT DISTINCT ZMESSAGETYPE FROM ZWAMESSAGE");
    codes.sort_unstable();
    for code in KNOWN_TYPE_CODES {
        assert!(
            codes.contains(&code),
            "missing type code {code} in {codes:?}"
        );
    }
    let unknown: Vec<i64> = codes
        .iter()
        .copied()
        .filter(|code| !KNOWN_TYPE_CODES.contains(code))
        .collect();
    assert_eq!(
        unknown.len(),
        1,
        "expected one unknown type code, got {codes:?}"
    );
}

#[test]
fn spanish_and_emoji_text_uses_cocoa_timestamps() {
    let conn = open_ro(&thousand().fixture.chat_storage);
    let texts = strings(
        &conn,
        "SELECT ZTEXT FROM ZWAMESSAGE WHERE ZTEXT IS NOT NULL",
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("reunión") && text.contains('👍')),
        "no message contains both reunión and 👍"
    );
    let cocoa: f64 = conn
        .query_row(
            "SELECT ZMESSAGEDATE FROM ZWAMESSAGE WHERE ZTEXT = ?1",
            [SPANISH_EMOJI],
            |row| row.get(0),
        )
        .expect("anchor timestamp");
    assert_eq!(cocoa, ANCHOR_UNIX - COCOA_UNIX_OFFSET);
    assert_eq!((cocoa + COCOA_UNIX_OFFSET).trunc() as i64, 1_700_000_000);
    let dates = reals(&conn, "SELECT ZMESSAGEDATE FROM ZWAMESSAGE");
    assert_eq!(dates.len(), 1000);
    for date in dates {
        let unix = (date + COCOA_UNIX_OFFSET).trunc() as i64;
        assert!(
            (1_600_000_000..1_900_000_000).contains(&unix),
            "ZMESSAGEDATE {date} is not a Cocoa timestamp (unix {unix})"
        );
    }
}

#[test]
fn contacts_plist_and_profile_names() {
    let shared = thousand();
    let contacts = open_ro(&shared.fixture.contacts);
    let contact: (String, String) = contacts
        .query_row(
            "SELECT ZWHATSAPPID, ZFULLNAME FROM ZWAADDRESSBOOKCONTACT",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("address book row");
    assert_eq!(contact, (CONTACT_JID.to_string(), CONTACT_NAME.to_string()));
    let plist = plist::Value::from_file(&shared.fixture.preferences).expect("plist");
    let own = plist
        .as_dictionary()
        .and_then(|dict| dict.get("OwnJabberID"))
        .and_then(|value| value.as_string());
    assert_eq!(own, Some(OWN_JID));
    let chat = open_ro(&shared.fixture.chat_storage);
    let push_names: i64 = chat
        .query_row(
            "SELECT COUNT(*) FROM ZWAPROFILEPUSHNAME
             WHERE ZJID IS NOT NULL AND ZPUSHNAME IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("push names");
    assert!(push_names >= 1);
    let replies: i64 = chat
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE
             WHERE ZSTANZAID IS NOT NULL AND ZPARENTMESSAGE IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("replies");
    assert!(replies >= 1);
}

#[test]
fn message_count_is_configurable_and_repeatable() {
    for count in [0_u64, 1, 17, 100] {
        let dir = TempDir::new().expect("temp dir");
        let fixture = build(dir.path(), &full(count)).expect("build");
        let conn = open_ro(&fixture.chat_storage);
        let got: i64 = conn
            .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
            .expect("count");
        assert_eq!(got, count as i64);
    }
    let left = TempDir::new().expect("temp dir");
    let right = TempDir::new().expect("temp dir");
    let left = build(left.path(), &full(40)).expect("left");
    let right = build(right.path(), &full(40)).expect("right");
    assert_eq!(
        message_rows(&left.chat_storage),
        message_rows(&right.chat_storage)
    );
}

#[test]
fn open_writer_leaves_an_uncheckpointed_wal() {
    let dir = TempDir::new().expect("temp dir");
    let fixture = build(dir.path(), &full(17)).expect("build");
    let writer = open_writer(&fixture).expect("writer");
    let chat_pk: i64 = writer
        .query_row(
            "SELECT Z_PK FROM ZWACHATSESSION WHERE ZSESSIONTYPE = 0 ORDER BY Z_PK",
            [],
            |row| row.get(0),
        )
        .expect("direct chat");
    for n in 0..5 {
        insert_message(
            &writer,
            &NewMessage {
                chat_pk,
                text: Some(format!("wal {n}")),
                is_from_me: true,
                cocoa_date: 721_700_000.0 + f64::from(n),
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
    }
    let writer_rows: i64 = writer
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("writer count");
    let wal = fixture.chat_storage.with_extension("sqlite-wal");
    let wal_len = std::fs::metadata(&wal).expect("wal exists").len();
    assert!(wal_len > 0, "ChatStorage.sqlite-wal is empty");

    let alone = TempDir::new().expect("copy dir");
    let alone_db = alone.path().join("ChatStorage.sqlite");
    std::fs::copy(&fixture.chat_storage, &alone_db).expect("copy main file");
    let copy = open_ro(&alone_db);
    let copy_rows: i64 = copy
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("copy count");
    assert!(
        copy_rows < writer_rows,
        "main file alone has {copy_rows} rows; writer sees {writer_rows}"
    );
    drop(writer);
}

#[test]
fn drop_optional_columns() {
    let dir = TempDir::new().expect("temp dir");
    let fixture = build(
        dir.path(),
        &Options {
            messages: 5,
            drop_optional: vec![
                "ZWAMESSAGE.ZMESSAGETYPE".to_string(),
                "ZWACHATSESSION.ZARCHIVED".to_string(),
                "ZWAMEDIAITEM.ZMEDIALOCALPATH".to_string(),
                "ZWAADDRESSBOOKCONTACT.ZFULLNAME".to_string(),
            ],
            drop_required: None,
        },
    )
    .expect("build");
    let chat = open_ro(&fixture.chat_storage);
    let messages = table_columns(&chat, "ZWAMESSAGE");
    assert!(!messages.iter().any(|name| name == "ZMESSAGETYPE"));
    assert!(messages.iter().any(|name| name == "ZTEXT"));
    assert!(messages.iter().any(|name| name == "ZFROMJID"));
    let chats = table_columns(&chat, "ZWACHATSESSION");
    assert!(!chats.iter().any(|name| name == "ZARCHIVED"));
    assert!(chats.iter().any(|name| name == "ZPARTNERNAME"));
    let media = table_columns(&chat, "ZWAMEDIAITEM");
    assert!(!media.iter().any(|name| name == "ZMEDIALOCALPATH"));
    assert!(media.iter().any(|name| name == "ZTITLE"));
    let contacts = open_ro(&fixture.contacts);
    let address = table_columns(&contacts, "ZWAADDRESSBOOKCONTACT");
    assert!(!address.iter().any(|name| name == "ZFULLNAME"));
    assert!(address.iter().any(|name| name == "ZWHATSAPPID"));
    let jid: String = contacts
        .query_row("SELECT ZWHATSAPPID FROM ZWAADDRESSBOOKCONTACT", [], |row| {
            row.get(0)
        })
        .expect("contact id");
    assert_eq!(jid, CONTACT_JID);
}

#[test]
fn drop_required_column() {
    const REQUIRED: [&str; 9] = [
        "ZWAMESSAGE.Z_PK",
        "ZWAMESSAGE.ZCHATSESSION",
        "ZWAMESSAGE.ZTEXT",
        "ZWAMESSAGE.ZISFROMME",
        "ZWAMESSAGE.ZMESSAGEDATE",
        "ZWACHATSESSION.Z_PK",
        "ZWACHATSESSION.ZCONTACTJID",
        "ZWACHATSESSION.ZSESSIONTYPE",
        "ZWACHATSESSION.ZPARTNERNAME",
    ];
    for column in REQUIRED {
        let (table, name) = column.split_once('.').expect("TABLE.COLUMN");
        let dir = TempDir::new().expect("temp dir");
        let fixture = build(
            dir.path(),
            &Options {
                messages: 4,
                drop_optional: Vec::new(),
                drop_required: Some(column.to_string()),
            },
        )
        .unwrap_or_else(|err| panic!("drop {column}: {err}"));
        let conn = open_ro(&fixture.chat_storage);
        let columns = table_columns(&conn, table);
        assert!(
            !columns.iter().any(|got| got == name),
            "{column} still present in {columns:?}"
        );
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
            .expect("count");
        assert_eq!(count, 4, "{column}");
    }
}

#[test]
fn rejected_drop_options_name_the_column() {
    let dir = TempDir::new().expect("temp dir");
    let required = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: vec!["ZWAMESSAGE.ZTEXT".to_string()],
            drop_required: None,
        },
    )
    .expect_err("required column is not optional");
    let required = required.to_string();
    assert!(required.contains("ZWAMESSAGE.ZTEXT"), "{required}");
    assert!(required.contains("required"), "{required}");

    let dir = TempDir::new().expect("temp dir");
    let optional = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: Some("ZWAMESSAGE.ZFROMJID".to_string()),
        },
    )
    .expect_err("optional column is not required");
    let optional = optional.to_string();
    assert!(optional.contains("ZWAMESSAGE.ZFROMJID"), "{optional}");
    assert!(optional.contains("optional"), "{optional}");

    let dir = TempDir::new().expect("temp dir");
    let unknown = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: vec!["NOPE.NOPE".to_string()],
            drop_required: None,
        },
    )
    .expect_err("unknown column");
    assert!(unknown.to_string().contains("NOPE.NOPE"), "{unknown}");
}

#[test]
fn mutation_helpers_insert_edit_and_delete() {
    let dir = TempDir::new().expect("temp dir");
    let fixture = build(dir.path(), &full(30)).expect("build");
    let conn = Connection::open(&fixture.chat_storage).expect("open writer");
    let before: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    let chat_pk: i64 = conn
        .query_row(
            "SELECT Z_PK FROM ZWACHATSESSION WHERE ZSESSIONTYPE = 0 ORDER BY Z_PK",
            [],
            |row| row.get(0),
        )
        .expect("direct chat");
    let parent: i64 = conn
        .query_row("SELECT Z_PK FROM ZWAMESSAGE ORDER BY Z_PK", [], |row| {
            row.get(0)
        })
        .expect("parent");
    let media: i64 = conn
        .query_row("SELECT Z_PK FROM ZWAMEDIAITEM ORDER BY Z_PK", [], |row| {
            row.get(0)
        })
        .expect("media");
    let pk = insert_message(
        &conn,
        &NewMessage {
            chat_pk,
            text: Some("nuevo mensaje".to_string()),
            is_from_me: true,
            cocoa_date: 721_692_900.0,
            from_jid: Some("15550007777@s.whatsapp.net".to_string()),
            group_member: None,
            message_type: Some(0),
            stanza_id: Some("stanza-nuevo".to_string()),
            push_name: Some("Nueva".to_string()),
            media_item: Some(media),
            parent_message: Some(parent),
        },
    )
    .expect("insert");
    let after: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    assert_eq!(after, before + 1);
    assert_eq!(field::<i64>(&conn, pk, "ZCHATSESSION"), chat_pk);
    assert_eq!(field::<String>(&conn, pk, "ZTEXT"), "nuevo mensaje");
    assert_eq!(field::<i64>(&conn, pk, "ZISFROMME"), 1);
    assert_eq!(field::<f64>(&conn, pk, "ZMESSAGEDATE"), 721_692_900.0);
    assert_eq!(
        field::<String>(&conn, pk, "ZFROMJID"),
        "15550007777@s.whatsapp.net"
    );
    assert_eq!(field::<Option<i64>>(&conn, pk, "ZGROUPMEMBER"), None);
    assert_eq!(field::<i64>(&conn, pk, "ZMESSAGETYPE"), 0);
    assert_eq!(field::<String>(&conn, pk, "ZSTANZAID"), "stanza-nuevo");
    assert_eq!(field::<String>(&conn, pk, "ZPUSHNAME"), "Nueva");
    assert_eq!(field::<i64>(&conn, pk, "ZMEDIAITEM"), media);
    assert_eq!(field::<i64>(&conn, pk, "ZPARENTMESSAGE"), parent);

    edit_message(&conn, pk, "cambiado").expect("edit");
    let text: String = conn
        .query_row(
            "SELECT ZTEXT FROM ZWAMESSAGE WHERE Z_PK = ?1",
            [pk],
            |row| row.get(0),
        )
        .expect("edited");
    assert_eq!(text, "cambiado");

    delete_for_everyone(&conn, pk).expect("delete for everyone");
    let deleted: (i64, Option<String>) = conn
        .query_row(
            "SELECT ZMESSAGETYPE, ZTEXT FROM ZWAMESSAGE WHERE Z_PK = ?1",
            [pk],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row remains");
    assert_eq!(deleted, (14, None));
    let still: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    assert_eq!(still, before + 1);

    delete_for_me(&conn, pk).expect("delete for me");
    let gone: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    assert_eq!(gone, before);
    let missing: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE WHERE Z_PK = ?1",
            [pk],
            |row| row.get(0),
        )
        .expect("missing");
    assert_eq!(missing, 0);

    let absent = edit_message(&conn, 9_999_999, "no").expect_err("missing row");
    assert!(absent.to_string().contains("9999999"), "{absent}");
    let absent = delete_for_everyone(&conn, 9_999_999).expect_err("missing row");
    assert!(absent.to_string().contains("9999999"), "{absent}");
    let absent = delete_for_me(&conn, 9_999_999).expect_err("missing row");
    assert!(absent.to_string().contains("9999999"), "{absent}");
}

#[test]
fn helpers_report_a_missing_text_column() {
    let dir = TempDir::new().expect("temp dir");
    let fixture = build(
        dir.path(),
        &Options {
            messages: 3,
            drop_optional: Vec::new(),
            drop_required: Some("ZWAMESSAGE.ZTEXT".to_string()),
        },
    )
    .expect("build");
    let conn = Connection::open(&fixture.chat_storage).expect("open writer");
    let edit = edit_message(&conn, 1, "x").expect_err("no ZTEXT");
    assert!(edit.to_string().contains("ZTEXT"), "{edit}");
    let deleted = delete_for_everyone(&conn, 1).expect_err("no ZTEXT");
    assert!(deleted.to_string().contains("ZTEXT"), "{deleted}");
    let before: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    delete_for_me(&conn, 1).expect("delete for me");
    let after: i64 = conn
        .query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("count");
    assert_eq!(after, before - 1);
    let chat_pk: i64 = conn
        .query_row("SELECT Z_PK FROM ZWACHATSESSION ORDER BY Z_PK", [], |row| {
            row.get(0)
        })
        .expect("chat");
    let pk = insert_message(
        &conn,
        &NewMessage {
            chat_pk,
            text: Some("omitido".to_string()),
            is_from_me: false,
            cocoa_date: 10.0,
            from_jid: None,
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .expect("insert without ZTEXT");
    let stored: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ZWAMESSAGE WHERE Z_PK = ?1",
            [pk],
            |row| row.get(0),
        )
        .expect("stored");
    assert_eq!(stored, 1);
}

struct Shared {
    _dir: TempDir,
    fixture: support::fixture::Fixture,
}

fn thousand() -> &'static Shared {
    use std::sync::OnceLock;
    static CELL: OnceLock<Shared> = OnceLock::new();
    CELL.get_or_init(|| {
        let dir = TempDir::new().expect("temp dir");
        let fixture = build(dir.path(), &full(1000)).expect("fixture");
        Shared { _dir: dir, fixture }
    })
}

fn full(messages: u64) -> Options {
    Options {
        messages,
        drop_optional: Vec::new(),
        drop_required: None,
    }
}

fn field<T: rusqlite::types::FromSql>(conn: &Connection, pk: i64, column: &str) -> T {
    conn.query_row(
        &format!("SELECT \"{column}\" FROM ZWAMESSAGE WHERE Z_PK = ?1"),
        [pk],
        |row| row.get(0),
    )
    .unwrap_or_else(|err| panic!("read {column} for {pk}: {err}"))
}

fn open_ro(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open read-only")
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let sql = format!("PRAGMA table_info(\"{table}\")");
    let mut stmt = conn.prepare(&sql).expect("table_info");
    stmt.query_map([], |row| row.get::<_, String>(1))
        .expect("rows")
        .map(|name| name.expect("column name"))
        .collect()
}

fn ints(conn: &Connection, sql: &str) -> Vec<i64> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("rows")
        .map(|value| value.expect("int"))
        .collect()
}

fn reals(conn: &Connection, sql: &str) -> Vec<f64> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("rows")
        .map(|value| value.expect("real"))
        .collect()
}

fn strings(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("rows")
        .map(|value| value.expect("text"))
        .collect()
}

fn message_rows(path: &Path) -> Vec<(i64, Option<String>, Option<i64>, f64)> {
    let conn = open_ro(path);
    let mut stmt = conn
        .prepare("SELECT Z_PK, ZTEXT, ZMESSAGETYPE, ZMESSAGEDATE FROM ZWAMESSAGE ORDER BY Z_PK")
        .expect("prepare");
    stmt.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .expect("rows")
    .map(|row| row.expect("message row"))
    .collect()
}
