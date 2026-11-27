//! Synthetic WhatsApp source databases for tests and manual runs.
//!
//! `build` writes a WAL-mode `ChatStorage.sqlite`, a `ContactsV2.sqlite`, and a preferences
//! plist containing `OwnJabberID`. Message dates are Cocoa seconds (Unix minus 978307200).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::types::Value;
use rusqlite::{Connection, params, params_from_iter};

const COCOA_UNIX_OFFSET: f64 = 978_307_200.0;
const ANCHOR_UNIX: f64 = 1_700_000_000.5;
const OWN_JID: &str = "15550001111@s.whatsapp.net";
const CONTACT_JID: &str = "15550002222@s.whatsapp.net";
const CONTACT_NAME: &str = "Ana Pérez";
const MEMBER_JID: &str = "15550004444@s.whatsapp.net";
const MEMBER_NAME: &str = "Luis Gómez";
const ORPHAN_JID: &str = "15550003333@s.whatsapp.net";
const DIRECT_CHAT: i64 = 1;
const GROUP_CHAT: i64 = 2;
const BROADCAST_CHAT: i64 = 3;
const ARCHIVED_CHAT: i64 = 4;
const UNKNOWN_TYPE: i64 = 99;
const DELETED_TYPE: i64 = 14;

const MESSAGE: &str = "ZWAMESSAGE";
const CHAT: &str = "ZWACHATSESSION";
const MEMBER: &str = "ZWAGROUPMEMBER";
const MEDIA: &str = "ZWAMEDIAITEM";
const PUSH: &str = "ZWAPROFILEPUSHNAME";
const ADDRESS: &str = "ZWAADDRESSBOOKCONTACT";

const CHAT_TABLES: [&str; 5] = [MESSAGE, CHAT, MEMBER, MEDIA, PUSH];

struct Column {
    table: &'static str,
    name: &'static str,
    sql_type: &'static str,
    required: bool,
    primary_key: bool,
}

const COLUMNS: &[Column] = &[
    Column {
        table: MESSAGE,
        name: "Z_PK",
        sql_type: "INTEGER",
        required: true,
        primary_key: true,
    },
    Column {
        table: MESSAGE,
        name: "ZCHATSESSION",
        sql_type: "INTEGER",
        required: true,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZTEXT",
        sql_type: "TEXT",
        required: true,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZISFROMME",
        sql_type: "INTEGER",
        required: true,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZMESSAGEDATE",
        sql_type: "REAL",
        required: true,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZFROMJID",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZGROUPMEMBER",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZMESSAGETYPE",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZSTANZAID",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZPUSHNAME",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZMEDIAITEM",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: MESSAGE,
        name: "ZPARENTMESSAGE",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: CHAT,
        name: "Z_PK",
        sql_type: "INTEGER",
        required: true,
        primary_key: true,
    },
    Column {
        table: CHAT,
        name: "ZCONTACTJID",
        sql_type: "TEXT",
        required: true,
        primary_key: false,
    },
    Column {
        table: CHAT,
        name: "ZSESSIONTYPE",
        sql_type: "INTEGER",
        required: true,
        primary_key: false,
    },
    Column {
        table: CHAT,
        name: "ZPARTNERNAME",
        sql_type: "TEXT",
        required: true,
        primary_key: false,
    },
    Column {
        table: CHAT,
        name: "ZARCHIVED",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: CHAT,
        name: "ZLASTMESSAGEDATE",
        sql_type: "REAL",
        required: false,
        primary_key: false,
    },
    Column {
        table: MEMBER,
        name: "Z_PK",
        sql_type: "INTEGER",
        required: false,
        primary_key: true,
    },
    Column {
        table: MEMBER,
        name: "ZMEMBERJID",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MEMBER,
        name: "ZCONTACTNAME",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MEDIA,
        name: "Z_PK",
        sql_type: "INTEGER",
        required: false,
        primary_key: true,
    },
    Column {
        table: MEDIA,
        name: "ZTITLE",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MEDIA,
        name: "ZMEDIALOCALPATH",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: MEDIA,
        name: "ZFILESIZE",
        sql_type: "INTEGER",
        required: false,
        primary_key: false,
    },
    Column {
        table: PUSH,
        name: "ZJID",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: PUSH,
        name: "ZPUSHNAME",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: ADDRESS,
        name: "ZWHATSAPPID",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
    Column {
        table: ADDRESS,
        name: "ZFULLNAME",
        sql_type: "TEXT",
        required: false,
        primary_key: false,
    },
];

/// Paths written by [`build`].
#[derive(Debug)]
pub struct Fixture {
    pub root: PathBuf,
    pub chat_storage: PathBuf,
    pub contacts: PathBuf,
    pub preferences: PathBuf,
}

/// How many messages to write, and which source columns to leave out.
pub struct Options {
    pub messages: u64,
    pub drop_optional: Vec<String>,
    pub drop_required: Option<String>,
}

/// One `ZWAMESSAGE` row. Absent fields are stored as NULL when the column exists.
pub struct NewMessage {
    pub chat_pk: i64,
    pub text: Option<String>,
    pub is_from_me: bool,
    pub cocoa_date: f64,
    pub from_jid: Option<String>,
    pub group_member: Option<i64>,
    pub message_type: Option<i64>,
    pub stanza_id: Option<String>,
    pub push_name: Option<String>,
    pub media_item: Option<i64>,
    pub parent_message: Option<i64>,
}

struct Seed {
    message: NewMessage,
    edit_to: Option<&'static str>,
    delete_everyone: bool,
}

/// Write the fixture under `root`, creating the directory if needed.
pub fn build(root: &Path, options: &Options) -> Result<Fixture> {
    validate(options)?;
    std::fs::create_dir_all(root).with_context(|| format!("create {}", root.display()))?;
    let chat_storage = root.join("ChatStorage.sqlite");
    let contacts = root.join("ContactsV2.sqlite");
    let preferences = root.join("group.net.whatsapp.WhatsApp.shared.plist");
    for path in [
        chat_storage.clone(),
        wal_sidecar(&chat_storage),
        shm_sidecar(&chat_storage),
        contacts.clone(),
        preferences.clone(),
    ] {
        remove_if_exists(&path)?;
    }

    let conn = Connection::open(&chat_storage)
        .with_context(|| format!("open {}", chat_storage.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .context("set journal_mode=WAL")?;
    let tx = conn
        .unchecked_transaction()
        .context("begin chat transaction")?;
    for table in CHAT_TABLES {
        create_table(&tx, table, options)?;
    }
    seed(&tx, options)?;
    tx.commit().context("commit chat storage")?;
    drop(conn);

    write_contacts(&contacts, options)?;
    write_preferences(&preferences)?;
    Ok(Fixture {
        root: root.to_path_buf(),
        chat_storage,
        contacts,
        preferences,
    })
}

/// Open `ChatStorage.sqlite` for writes and set `PRAGMA wal_autocheckpoint = 0`.
///
/// The journal stays WAL. Keep the returned connection alive to keep the WAL
/// pending; dropping it lets SQLite checkpoint and can remove
/// `ChatStorage.sqlite-wal`. `insert_message`, `edit_message`,
/// `delete_for_everyone`, and `delete_for_me` take this connection.
pub fn open_writer(fixture: &Fixture) -> rusqlite::Result<Connection> {
    let conn = Connection::open(&fixture.chat_storage)?;
    conn.pragma_update(None, "wal_autocheckpoint", 0)?;
    Ok(conn)
}

/// Insert one `ZWAMESSAGE` row and return its `Z_PK`.
pub fn insert_message(conn: &Connection, message: &NewMessage) -> Result<i64> {
    require_column(conn, MESSAGE, "Z_PK")?;
    let pk = next_pk(conn)?;
    write_message(conn, Some(pk), message)?;
    Ok(pk)
}

/// Replace `ZTEXT` on an existing message.
pub fn edit_message(conn: &Connection, pk: i64, text: &str) -> Result<()> {
    require_column(conn, MESSAGE, "ZTEXT")?;
    require_column(conn, MESSAGE, "Z_PK")?;
    let changed = conn.execute(
        "UPDATE \"ZWAMESSAGE\" SET \"ZTEXT\" = ?1 WHERE \"Z_PK\" = ?2",
        params![text, pk],
    )?;
    if changed != 1 {
        bail!("no ZWAMESSAGE row with Z_PK {pk}");
    }
    Ok(())
}

/// Mark a message deleted for everyone: `ZMESSAGETYPE` 14 and `ZTEXT` NULL. The row stays.
pub fn delete_for_everyone(conn: &Connection, pk: i64) -> Result<()> {
    require_column(conn, MESSAGE, "ZTEXT")?;
    require_column(conn, MESSAGE, "ZMESSAGETYPE")?;
    require_column(conn, MESSAGE, "Z_PK")?;
    let changed = conn.execute(
        "UPDATE \"ZWAMESSAGE\" SET \"ZMESSAGETYPE\" = ?1, \"ZTEXT\" = NULL WHERE \"Z_PK\" = ?2",
        params![DELETED_TYPE, pk],
    )?;
    if changed != 1 {
        bail!("no ZWAMESSAGE row with Z_PK {pk}");
    }
    Ok(())
}

/// Remove a message row ("delete for me").
pub fn delete_for_me(conn: &Connection, pk: i64) -> Result<()> {
    require_column(conn, MESSAGE, "Z_PK")?;
    let changed = conn.execute(
        "DELETE FROM \"ZWAMESSAGE\" WHERE \"Z_PK\" = ?1",
        params![pk],
    )?;
    if changed != 1 {
        bail!("no ZWAMESSAGE row with Z_PK {pk}");
    }
    Ok(())
}

fn validate(options: &Options) -> Result<()> {
    if let Some(name) = &options.drop_required {
        match find_column(name) {
            None => bail!("unknown column {name}"),
            Some(column) if !column.required => {
                bail!("{name} is optional; pass it via drop_optional");
            }
            Some(_) => {}
        }
    }
    for name in &options.drop_optional {
        match find_column(name) {
            None => bail!("unknown column {name}"),
            Some(column) if column.required => {
                bail!("{name} is required; pass it via drop_required");
            }
            Some(_) => {}
        }
    }
    Ok(())
}

fn find_column(id: &str) -> Option<&'static Column> {
    COLUMNS.iter().find(|column| column_id(column) == id)
}

fn column_id(column: &Column) -> String {
    format!("{}.{}", column.table, column.name)
}

fn is_dropped(column: &Column, options: &Options) -> bool {
    let id = column_id(column);
    options.drop_optional.iter().any(|name| name == &id)
        || options.drop_required.as_ref() == Some(&id)
}

fn create_table(conn: &Connection, table: &str, options: &Options) -> Result<()> {
    let columns: Vec<&Column> = COLUMNS
        .iter()
        .filter(|column| column.table == table && !is_dropped(column, options))
        .collect();
    if columns.is_empty() {
        return Ok(());
    }
    let body = columns
        .iter()
        .map(|column| {
            if column.primary_key {
                format!("\"{}\" {} PRIMARY KEY", column.name, column.sql_type)
            } else {
                format!("\"{}\" {}", column.name, column.sql_type)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    conn.execute(&format!("CREATE TABLE \"{table}\" ({body})"), [])?;
    Ok(())
}

fn seed(conn: &Connection, options: &Options) -> Result<()> {
    insert_chats(conn)?;
    insert_member(conn)?;
    insert_media(conn)?;
    insert_push_names(conn)?;
    let has_pk = column_exists(conn, MESSAGE, "Z_PK")?;
    for index in 0..options.messages {
        let seed = message_seed(index);
        let pk = if has_pk {
            Some(insert_message(conn, &seed.message)?)
        } else {
            write_message(conn, None, &seed.message)?;
            None
        };
        if let Some(pk) = pk {
            if let Some(text) = seed.edit_to
                && column_exists(conn, MESSAGE, "ZTEXT")?
            {
                edit_message(conn, pk, text)?;
            }
            if seed.delete_everyone
                && column_exists(conn, MESSAGE, "ZTEXT")?
                && column_exists(conn, MESSAGE, "ZMESSAGETYPE")?
            {
                delete_for_everyone(conn, pk)?;
            }
        }
    }
    refresh_last_message_dates(conn)?;
    Ok(())
}

fn insert_chats(conn: &Connection) -> Result<()> {
    let chats = [
        (DIRECT_CHAT, CONTACT_JID, 0, "Ana Pérez", 0),
        (GROUP_CHAT, "120363000000000001@g.us", 1, "Familia", 0),
        (BROADCAST_CHAT, "15550005555@broadcast", 2, "Difusión", 0),
        (
            ARCHIVED_CHAT,
            "15550006666@s.whatsapp.net",
            0,
            "Archivado",
            1,
        ),
    ];
    for (pk, jid, session_type, partner, archived) in chats {
        let pairs = vec![
            ("Z_PK", Value::Integer(pk)),
            ("ZCONTACTJID", Value::Text(jid.to_string())),
            ("ZSESSIONTYPE", Value::Integer(session_type)),
            ("ZPARTNERNAME", Value::Text(partner.to_string())),
            ("ZARCHIVED", Value::Integer(archived)),
        ];
        insert_existing(conn, CHAT, pairs)?;
    }
    Ok(())
}

fn insert_member(conn: &Connection) -> Result<()> {
    insert_existing(
        conn,
        MEMBER,
        vec![
            ("Z_PK", Value::Integer(1)),
            ("ZMEMBERJID", Value::Text(MEMBER_JID.to_string())),
            ("ZCONTACTNAME", Value::Text(MEMBER_NAME.to_string())),
        ],
    )
}

fn insert_media(conn: &Connection) -> Result<()> {
    let rows = [
        (1, "foto", "IMG-2026-foto.jpg", 12_345),
        (2, "video", "VID-2026-clip.mp4", 54_321),
        (3, "nota", "AUD-2026-nota.m4a", 8_192),
        (4, "acta", "DOC-2026-acta.pdf", 20_000),
        (5, "sticker", "STK-2026-cara.webp", 4_096),
    ];
    for (pk, title, path, size) in rows {
        insert_existing(
            conn,
            MEDIA,
            vec![
                ("Z_PK", Value::Integer(pk)),
                ("ZTITLE", Value::Text(title.to_string())),
                ("ZMEDIALOCALPATH", Value::Text(path.to_string())),
                ("ZFILESIZE", Value::Integer(size)),
            ],
        )?;
    }
    Ok(())
}

fn insert_push_names(conn: &Connection) -> Result<()> {
    for (jid, name) in [(CONTACT_JID, "Anita"), (MEMBER_JID, "Luis")] {
        insert_existing(
            conn,
            PUSH,
            vec![
                ("ZJID", Value::Text(jid.to_string())),
                ("ZPUSHNAME", Value::Text(name.to_string())),
            ],
        )?;
    }
    Ok(())
}

fn refresh_last_message_dates(conn: &Connection) -> Result<()> {
    if !column_exists(conn, CHAT, "ZLASTMESSAGEDATE")?
        || !column_exists(conn, CHAT, "Z_PK")?
        || !column_exists(conn, MESSAGE, "ZMESSAGEDATE")?
        || !column_exists(conn, MESSAGE, "ZCHATSESSION")?
    {
        return Ok(());
    }
    conn.execute(
        "UPDATE \"ZWACHATSESSION\" SET \"ZLASTMESSAGEDATE\" = (
            SELECT MAX(\"ZMESSAGEDATE\") FROM \"ZWAMESSAGE\"
            WHERE \"ZWAMESSAGE\".\"ZCHATSESSION\" = \"ZWACHATSESSION\".\"Z_PK\"
         )",
        [],
    )?;
    Ok(())
}

fn message_seed(index: u64) -> Seed {
    let cocoa = |slot: u64| (1_700_000_100.0 + slot as f64) - COCOA_UNIX_OFFSET;
    let plain = |chat_pk, text: &str, from_me, slot, ty: i64| NewMessage {
        chat_pk,
        text: Some(text.to_string()),
        is_from_me: from_me,
        cocoa_date: cocoa(slot),
        from_jid: None,
        group_member: None,
        message_type: Some(ty),
        stanza_id: None,
        push_name: None,
        media_item: None,
        parent_message: None,
    };
    match index {
        0 => Seed {
            message: NewMessage {
                chat_pk: DIRECT_CHAT,
                text: Some("La reunión es mañana 👍".to_string()),
                is_from_me: false,
                cocoa_date: ANCHOR_UNIX - COCOA_UNIX_OFFSET,
                from_jid: Some(CONTACT_JID.to_string()),
                group_member: None,
                message_type: Some(0),
                stanza_id: None,
                push_name: Some("Anita".to_string()),
                media_item: None,
                parent_message: None,
            },
            edit_to: None,
            delete_everyone: false,
        },
        1 => {
            let mut message = plain(DIRECT_CHAT, "foto del parque", false, index, 1);
            message.media_item = Some(1);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        2 => {
            let mut message = plain(DIRECT_CHAT, "video", false, index, 2);
            message.media_item = Some(2);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        3 => {
            let mut message = plain(DIRECT_CHAT, "nota de voz", false, index, 3);
            message.media_item = Some(3);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        4 => Seed {
            message: plain(DIRECT_CHAT, "Contacto: Ana Pérez", false, index, 4),
            edit_to: None,
            delete_everyone: false,
        },
        5 => Seed {
            message: plain(DIRECT_CHAT, "ubicación", false, index, 5),
            edit_to: None,
            delete_everyone: false,
        },
        6 => Seed {
            message: plain(DIRECT_CHAT, "cambió el asunto", true, index, 6),
            edit_to: None,
            delete_everyone: false,
        },
        7 => Seed {
            message: plain(DIRECT_CHAT, "https://example.com", false, index, 7),
            edit_to: None,
            delete_everyone: false,
        },
        8 => {
            let mut message = plain(DIRECT_CHAT, "acta.pdf", false, index, 8);
            message.media_item = Some(4);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        9 => {
            let mut message = plain(DIRECT_CHAT, "sticker", true, index, 15);
            message.media_item = Some(5);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        10 => Seed {
            message: plain(DIRECT_CHAT, "código raro", false, index, UNKNOWN_TYPE),
            edit_to: None,
            delete_everyone: false,
        },
        11 => {
            let mut message = plain(GROUP_CHAT, "hola grupo", false, index, 0);
            message.group_member = Some(1);
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        12 => {
            let mut message = plain(GROUP_CHAT, "sin ficha de miembro", false, index, 0);
            message.from_jid = Some(ORPHAN_JID.to_string());
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        13 => Seed {
            message: plain(DIRECT_CHAT, "borrador", true, index, 0),
            edit_to: Some("texto editado"),
            delete_everyone: false,
        },
        14 => Seed {
            message: plain(DIRECT_CHAT, "se borra", false, index, 0),
            edit_to: None,
            delete_everyone: true,
        },
        15 => Seed {
            message: plain(BROADCAST_CHAT, "aviso", true, index, 0),
            edit_to: None,
            delete_everyone: false,
        },
        16 => {
            let mut message = plain(DIRECT_CHAT, "respuesta", true, index, 0);
            message.parent_message = Some(1);
            message.stanza_id = Some("stanza-respuesta-1".to_string());
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
        _ => {
            let chat_pk = match index % 3 {
                0 => DIRECT_CHAT,
                1 => GROUP_CHAT,
                _ => BROADCAST_CHAT,
            };
            let outgoing = index.is_multiple_of(2);
            let mut message = plain(chat_pk, &format!("mensaje {index:05}"), outgoing, index, 0);
            if !outgoing && chat_pk == GROUP_CHAT {
                message.group_member = Some(1);
            } else if !outgoing {
                message.from_jid = Some(CONTACT_JID.to_string());
            }
            Seed {
                message,
                edit_to: None,
                delete_everyone: false,
            }
        }
    }
}

fn write_message(conn: &Connection, pk: Option<i64>, message: &NewMessage) -> Result<()> {
    let mut pairs = Vec::new();
    if let Some(pk) = pk {
        pairs.push(("Z_PK", Value::Integer(pk)));
    }
    pairs.push(("ZCHATSESSION", Value::Integer(message.chat_pk)));
    pairs.push(("ZTEXT", opt_text(message.text.as_deref())));
    pairs.push(("ZISFROMME", Value::Integer(i64::from(message.is_from_me))));
    pairs.push(("ZMESSAGEDATE", Value::Real(message.cocoa_date)));
    pairs.push(("ZFROMJID", opt_text(message.from_jid.as_deref())));
    pairs.push(("ZGROUPMEMBER", opt_int(message.group_member)));
    pairs.push(("ZMESSAGETYPE", opt_int(message.message_type)));
    pairs.push(("ZSTANZAID", opt_text(message.stanza_id.as_deref())));
    pairs.push(("ZPUSHNAME", opt_text(message.push_name.as_deref())));
    pairs.push(("ZMEDIAITEM", opt_int(message.media_item)));
    pairs.push(("ZPARENTMESSAGE", opt_int(message.parent_message)));
    insert_existing(conn, MESSAGE, pairs)
}

fn next_pk(conn: &Connection) -> Result<i64> {
    let pk = conn.query_row(
        "SELECT COALESCE(MAX(\"Z_PK\"), 0) + 1 FROM \"ZWAMESSAGE\"",
        [],
        |row| row.get(0),
    )?;
    Ok(pk)
}

fn write_contacts(path: &Path, options: &Options) -> Result<()> {
    let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
    create_table(&conn, ADDRESS, options)?;
    insert_existing(
        &conn,
        ADDRESS,
        vec![
            ("ZWHATSAPPID", Value::Text(CONTACT_JID.to_string())),
            ("ZFULLNAME", Value::Text(CONTACT_NAME.to_string())),
        ],
    )?;
    Ok(())
}

fn write_preferences(path: &Path) -> Result<()> {
    let mut dict = plist::Dictionary::new();
    dict.insert(
        "OwnJabberID".to_string(),
        plist::Value::String(OWN_JID.to_string()),
    );
    plist::Value::Dictionary(dict)
        .to_file_xml(path)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn insert_existing(conn: &Connection, table: &str, pairs: Vec<(&str, Value)>) -> Result<()> {
    let mut kept = Vec::new();
    for (name, value) in pairs {
        if column_exists(conn, table, name)? {
            kept.push((name, value));
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    let names = kept
        .iter()
        .map(|(name, _)| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = std::iter::repeat_n("?", kept.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("INSERT INTO \"{table}\" ({names}) VALUES ({placeholders})");
    let values = kept.into_iter().map(|(_, value)| value);
    conn.execute(&sql, params_from_iter(values))?;
    Ok(())
}

fn require_column(conn: &Connection, table: &str, column: &str) -> Result<()> {
    if column_exists(conn, table, column)? {
        Ok(())
    } else {
        bail!("{table}.{column} is missing");
    }
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn opt_text(value: Option<&str>) -> Value {
    match value {
        Some(text) => Value::Text(text.to_string()),
        None => Value::Null,
    }
}

fn opt_int(value: Option<i64>) -> Value {
    match value {
        Some(value) => Value::Integer(value),
        None => Value::Null,
    }
}

fn wal_sidecar(chat_storage: &Path) -> PathBuf {
    chat_storage.with_extension("sqlite-wal")
}

fn shm_sidecar(chat_storage: &Path) -> PathBuf {
    chat_storage.with_extension("sqlite-shm")
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("remove {}", path.display())),
    }
}
