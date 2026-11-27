//! Decode a ChatStorage snapshot into a [`SyncBatch`](crate::index::rows::SyncBatch).
//!
//! `absent` is the missing optional columns reported by [`schema::check`](crate::source::schema::check).
//! Those columns are selected as NULL. Address-book names fall back to a group member's
//! contact name, and profile push names fall back to the sender's latest message push
//! name. Partner names stay on the chat. Group senders use the group-member record,
//! then `ZFROMJID`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, Row};

use crate::index::rows::{SourceChat, SourceMessage, SourcePerson, SyncBatch};
use crate::index::time::cocoa_to_unix;
use crate::source::mapping::{self, Column};
use crate::source::schema;

/// Read `chat_storage` into the rows a sync stores.
///
/// `contacts_db` is the address-book snapshot, or `None` when that file was not
/// copied. `own_jid` is `OwnJabberID` when locate read it from the preferences
/// plist. Problems opening the address book become warnings; they do not fail
/// the decode. `source_pks_in_window` stays empty: the reply window is applied
/// by sync, which is the only caller that knows it.
pub fn decode(
    chat_storage: &Connection,
    absent: &[&Column],
    contacts_db: Option<&Path>,
    own_jid: Option<&str>,
) -> rusqlite::Result<SyncBatch> {
    let mut missing_contacts = Vec::new();
    let contact_rows = read_contacts(contacts_db, &mut missing_contacts)?;
    let mut skips = Skips::default();
    let raw_chats = read_chats(chat_storage, absent, &mut skips)?;
    let members = read_members(chat_storage, absent)?;
    let media = read_media(chat_storage, absent)?;
    let pushes = read_pushes(chat_storage, absent)?;

    let mut people: BTreeMap<String, Names> = BTreeMap::new();
    let mut unknown_sessions: BTreeMap<i64, usize> = BTreeMap::new();
    let mut kinds: BTreeMap<i64, &'static str> = BTreeMap::new();
    let mut chats = Vec::new();
    for raw in raw_chats {
        let Some(code) = raw.session else {
            continue;
        };
        let Some(kind) = mapping::session_kind(code) else {
            *unknown_sessions.entry(code).or_default() += 1;
            continue;
        };
        if kind == mapping::CHAT_DIRECT {
            people.entry(raw.jid.clone()).or_default();
        }
        kinds.insert(raw.pk, kind);
        chats.push(SourceChat {
            pk: raw.pk,
            jid: raw.jid,
            kind: kind.to_string(),
            partner_name: raw.partner_name,
            archived: raw.archived,
        });
    }

    for member in members.values() {
        people.entry(member.jid.clone()).or_default();
    }
    for (jid, name) in contact_rows {
        let slot = people.entry(jid).or_default();
        prefer_name(&mut slot.address_book, name);
    }
    apply_member_names(&mut people, &members);
    for (jid, name) in pushes {
        let slot = people.entry(jid).or_default();
        prefer_name(&mut slot.push, name);
    }

    let mut unknown_types: BTreeMap<i64, usize> = BTreeMap::new();
    let mut message_push: BTreeMap<String, (i64, String)> = BTreeMap::new();
    let mut messages = Vec::new();
    for raw in read_messages(chat_storage, absent, &mut skips)? {
        let kind = match raw.message_type {
            Some(code) => {
                let kind = mapping::message_kind(code);
                if kind == mapping::KIND_OTHER {
                    *unknown_types.entry(code).or_default() += 1;
                }
                kind
            }
            None => mapping::KIND_OTHER,
        };
        let sender = sender_jid(
            kinds.get(&raw.chat_pk).copied(),
            raw.from_jid,
            raw.member,
            &members,
        );
        if let Some(jid) = sender.clone() {
            people.entry(jid.clone()).or_default();
            if let Some(name) = raw.push.clone().filter(|name| !name.is_empty()) {
                let replace = message_push.get(&jid).is_none_or(|(pk, _)| raw.pk > *pk);
                if replace {
                    message_push.insert(jid, (raw.pk, name));
                }
            }
        }
        let (media_name, media_size) = raw
            .media
            .and_then(|pk| media.get(&pk))
            .map(|item| (item.name.clone(), item.size))
            .unwrap_or((None, None));
        messages.push(SourceMessage {
            pk: raw.pk,
            chat_pk: raw.chat_pk,
            ts: cocoa_to_unix(raw.cocoa),
            outgoing: raw.outgoing,
            sender_jid: sender,
            kind: kind.to_string(),
            text: raw.text,
            media_name,
            media_size,
            reply_to_pk: raw.reply_to,
            stanza_id: raw.stanza,
            source_deleted: kind == mapping::KIND_DELETED,
        });
    }
    for (jid, (_pk, name)) in message_push {
        let slot = people.entry(jid).or_default();
        if slot.push.as_deref().is_none_or(str::is_empty) {
            slot.push = Some(name);
        }
    }

    chats.sort_by(by_chat);
    messages.sort_by(by_message);
    let mut people: Vec<SourcePerson> = people
        .into_iter()
        .map(|(jid, names)| SourcePerson {
            jid,
            address_book_name: names.address_book,
            push_name: names.push,
        })
        .collect();
    people.sort_by(|left, right| left.jid.as_bytes().cmp(right.jid.as_bytes()));

    let mut warnings = column_warnings(absent, &missing_contacts);
    push_skip(
        &mut warnings,
        skips.chat_id,
        "chat",
        "chats",
        "without an id",
    );
    push_skip(
        &mut warnings,
        skips.chat_jid,
        "chat",
        "chats",
        "without a JID",
    );
    push_skip(
        &mut warnings,
        skips.chat_session,
        "chat",
        "chats",
        "without a session type",
    );
    push_skip(
        &mut warnings,
        skips.message_id,
        "message",
        "messages",
        "without an id",
    );
    push_skip(
        &mut warnings,
        skips.message_chat,
        "message",
        "messages",
        "without a chat",
    );
    push_skip(
        &mut warnings,
        skips.message_date,
        "message",
        "messages",
        "without a date",
    );
    for (code, count) in unknown_sessions {
        let count = count_label(count, "chat", "chats");
        warnings.push(format!("unknown session type {code} ({count})"));
    }
    for (code, count) in unknown_types {
        let count = count_label(count, "message", "messages");
        warnings.push(format!("unknown message type code {code} ({count})"));
    }

    Ok(SyncBatch {
        chats,
        people,
        messages,
        own_jid: own_jid.map(str::to_string),
        source_pks_in_window: Vec::new(),
        warnings,
    })
}

#[derive(Default)]
struct Names {
    address_book: Option<String>,
    push: Option<String>,
}

#[derive(Default)]
struct Skips {
    chat_id: usize,
    chat_jid: usize,
    chat_session: usize,
    message_id: usize,
    message_chat: usize,
    message_date: usize,
}

struct Member {
    jid: String,
    contact_name: Option<String>,
}

struct RawChat {
    pk: i64,
    jid: String,
    session: Option<i64>,
    partner_name: Option<String>,
    archived: bool,
}

struct RawMessage {
    pk: i64,
    chat_pk: i64,
    cocoa: f64,
    outgoing: bool,
    from_jid: Option<String>,
    member: Option<i64>,
    message_type: Option<i64>,
    text: Option<String>,
    media: Option<i64>,
    reply_to: Option<i64>,
    stanza: Option<String>,
    push: Option<String>,
}

struct Media {
    name: Option<String>,
    size: Option<i64>,
}

fn by_chat(left: &SourceChat, right: &SourceChat) -> Ordering {
    left.pk
        .cmp(&right.pk)
        .then(left.jid.as_bytes().cmp(right.jid.as_bytes()))
}

fn by_message(left: &SourceMessage, right: &SourceMessage) -> Ordering {
    left.pk
        .cmp(&right.pk)
        .then(left.chat_pk.cmp(&right.chat_pk))
        .then(left.ts.cmp(&right.ts))
}

fn sender_jid(
    chat_kind: Option<&str>,
    from_jid: Option<String>,
    member: Option<i64>,
    members: &BTreeMap<i64, Member>,
) -> Option<String> {
    if chat_kind == Some(mapping::CHAT_GROUP)
        && let Some(member) = member.and_then(|pk| members.get(&pk))
    {
        return Some(member.jid.clone());
    }
    from_jid
}

/// Keep a present name. An empty string is present, but it does not hide a
/// non-empty one. Otherwise the byte-wise lesser name wins.
fn prefer_name(slot: &mut Option<String>, incoming: Option<String>) {
    let Some(incoming) = incoming else {
        return;
    };
    match slot {
        None => *slot = Some(incoming),
        Some(current) if current.is_empty() && !incoming.is_empty() => *slot = Some(incoming),
        Some(current) if !incoming.is_empty() && incoming.as_bytes() < current.as_bytes() => {
            *slot = Some(incoming);
        }
        Some(_) => {}
    }
}

/// Byte-wise minimum of non-empty fallback names. Empty strings are not a name.
fn prefer_fallback(slot: &mut Option<String>, incoming: Option<String>) {
    let Some(incoming) = incoming.filter(|name| !name.is_empty()) else {
        return;
    };
    match slot {
        None => *slot = Some(incoming),
        Some(current) if incoming.as_bytes() < current.as_bytes() => *slot = Some(incoming),
        Some(_) => {}
    }
}

fn apply_member_names(people: &mut BTreeMap<String, Names>, members: &BTreeMap<i64, Member>) {
    let mut fallbacks: BTreeMap<String, Option<String>> = BTreeMap::new();
    for member in members.values() {
        prefer_fallback(
            fallbacks.entry(member.jid.clone()).or_default(),
            member.contact_name.clone(),
        );
    }
    for (jid, name) in fallbacks {
        let Some(name) = name else {
            continue;
        };
        let slot = people.entry(jid).or_default();
        if slot.address_book.as_deref().is_none_or(str::is_empty) {
            slot.address_book = Some(name);
        }
    }
}

fn count_label(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn push_skip(warnings: &mut Vec<String>, count: usize, singular: &str, plural: &str, reason: &str) {
    if count == 0 {
        return;
    }
    let count = count_label(count, singular, plural);
    warnings.push(format!("skipped {count} {reason}"));
}

fn is_absent(absent: &[&Column], table: &str, name: &str) -> bool {
    absent.iter().any(|column| {
        column.table.eq_ignore_ascii_case(table) && column.name.eq_ignore_ascii_case(name)
    })
}

/// SQLite treats an unknown `"name"` as a string literal. Brackets stay identifiers,
/// so a column the caller did not list as absent fails the query instead of
/// coming back as the column's own name.
fn quote(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

fn projection(absent: &[&Column], table: &str, columns: &[&str]) -> String {
    columns
        .iter()
        .map(|name| {
            if is_absent(absent, table, name) {
                "NULL".to_string()
            } else {
                quote(name)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn select_sql(absent: &[&Column], table: &str, columns: &[&str], order: Option<&str>) -> String {
    let order_sql = match order {
        Some(column) if !is_absent(absent, table, column) => {
            format!(" ORDER BY {} ASC", quote(column))
        }
        _ => String::new(),
    };
    format!(
        "SELECT {} FROM {}{order_sql}",
        projection(absent, table, columns),
        quote(table)
    )
}

fn load_rows<T>(
    conn: &Connection,
    sql: &str,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    let mut stmt = conn.prepare(sql)?;
    let mapped = stmt.query_map([], map)?;
    let mut rows = Vec::new();
    for row in mapped {
        rows.push(row?);
    }
    Ok(rows)
}

fn flag(value: Option<i64>) -> bool {
    value.is_some_and(|value| value != 0)
}

fn read_chats(
    conn: &Connection,
    absent: &[&Column],
    skips: &mut Skips,
) -> rusqlite::Result<Vec<RawChat>> {
    let table = mapping::chat_session::TABLE;
    let columns = [
        mapping::chat_session::Z_PK,
        mapping::chat_session::ZCONTACTJID,
        mapping::chat_session::ZSESSIONTYPE,
        mapping::chat_session::ZPARTNERNAME,
        mapping::chat_session::ZARCHIVED,
    ];
    let sql = select_sql(absent, table, &columns, Some(mapping::chat_session::Z_PK));
    let rows = load_rows(conn, &sql, |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<i64>>(4)?,
        ))
    })?;
    let mut chats = Vec::new();
    for (pk, jid, session, partner_name, archived) in rows {
        if pk.is_none() {
            skips.chat_id += 1;
        }
        if jid.is_none() {
            skips.chat_jid += 1;
        }
        if session.is_none() {
            skips.chat_session += 1;
        }
        let (Some(pk), Some(jid), Some(session)) = (pk, jid, session) else {
            continue;
        };
        chats.push(RawChat {
            pk,
            jid,
            session: Some(session),
            partner_name,
            archived: flag(archived),
        });
    }
    Ok(chats)
}

fn read_members(conn: &Connection, absent: &[&Column]) -> rusqlite::Result<BTreeMap<i64, Member>> {
    let table = mapping::group_member::TABLE;
    if is_absent(absent, table, mapping::group_member::Z_PK) {
        return Ok(BTreeMap::new());
    }
    let columns = [
        mapping::group_member::Z_PK,
        mapping::group_member::ZMEMBERJID,
        mapping::group_member::ZCONTACTNAME,
    ];
    let sql = select_sql(absent, table, &columns, Some(mapping::group_member::Z_PK));
    let rows = load_rows(conn, &sql, |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut members: BTreeMap<i64, Member> = BTreeMap::new();
    for (pk, jid, contact_name) in rows {
        let (Some(pk), Some(jid)) = (pk, jid) else {
            continue;
        };
        let member = Member { jid, contact_name };
        match members.get_mut(&pk) {
            Some(current) if member.jid.as_bytes() < current.jid.as_bytes() => *current = member,
            Some(_) => {}
            None => {
                members.insert(pk, member);
            }
        }
    }
    Ok(members)
}

fn read_media(conn: &Connection, absent: &[&Column]) -> rusqlite::Result<BTreeMap<i64, Media>> {
    let table = mapping::media_item::TABLE;
    if is_absent(absent, table, mapping::media_item::Z_PK) {
        return Ok(BTreeMap::new());
    }
    let columns = [
        mapping::media_item::Z_PK,
        mapping::media_item::ZMEDIALOCALPATH,
        mapping::media_item::ZFILESIZE,
    ];
    let sql = select_sql(absent, table, &columns, Some(mapping::media_item::Z_PK));
    let rows = load_rows(conn, &sql, |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut media: BTreeMap<i64, Media> = BTreeMap::new();
    for (pk, path, size) in rows {
        let Some(pk) = pk else {
            continue;
        };
        let name = path.as_deref().and_then(file_name);
        match media.get_mut(&pk) {
            Some(slot) => {
                prefer_name(&mut slot.name, name);
                match (slot.size, size) {
                    (None, Some(size)) => slot.size = Some(size),
                    (Some(current), Some(size)) if size < current => slot.size = Some(size),
                    _ => {}
                }
            }
            None => {
                media.insert(pk, Media { name, size });
            }
        }
    }
    Ok(media)
}

fn file_name(path: &str) -> Option<String> {
    let name = Path::new(path).file_name()?.to_string_lossy();
    if name.is_empty() {
        None
    } else {
        Some(name.into_owned())
    }
}

fn read_pushes(
    conn: &Connection,
    absent: &[&Column],
) -> rusqlite::Result<Vec<(String, Option<String>)>> {
    let table = mapping::profile_push_name::TABLE;
    if is_absent(absent, table, mapping::profile_push_name::ZJID) {
        return Ok(Vec::new());
    }
    let columns = [
        mapping::profile_push_name::ZJID,
        mapping::profile_push_name::ZPUSHNAME,
    ];
    let sql = select_sql(absent, table, &columns, None);
    let rows = load_rows(conn, &sql, |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
        ))
    })?;
    Ok(rows
        .into_iter()
        .filter_map(|(jid, name)| jid.map(|jid| (jid, name)))
        .collect())
}

fn read_messages(
    conn: &Connection,
    absent: &[&Column],
    skips: &mut Skips,
) -> rusqlite::Result<Vec<RawMessage>> {
    let table = mapping::message::TABLE;
    let columns = [
        mapping::message::Z_PK,
        mapping::message::ZCHATSESSION,
        mapping::message::ZTEXT,
        mapping::message::ZISFROMME,
        mapping::message::ZMESSAGEDATE,
        mapping::message::ZFROMJID,
        mapping::message::ZGROUPMEMBER,
        mapping::message::ZMESSAGETYPE,
        mapping::message::ZMEDIAITEM,
        mapping::message::ZPARENTMESSAGE,
        mapping::message::ZSTANZAID,
        mapping::message::ZPUSHNAME,
    ];
    let sql = select_sql(absent, table, &columns, Some(mapping::message::Z_PK));
    let rows = load_rows(conn, &sql, |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<f64>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<i64>>(7)?,
            row.get::<_, Option<i64>>(8)?,
            row.get::<_, Option<i64>>(9)?,
            row.get::<_, Option<String>>(10)?,
            row.get::<_, Option<String>>(11)?,
        ))
    })?;
    let mut messages = Vec::new();
    for (
        pk,
        chat_pk,
        text,
        from_me,
        cocoa,
        from_jid,
        member,
        message_type,
        media,
        reply_to,
        stanza,
        push,
    ) in rows
    {
        if pk.is_none() {
            skips.message_id += 1;
        }
        if chat_pk.is_none() {
            skips.message_chat += 1;
        }
        if cocoa.is_none() {
            skips.message_date += 1;
        }
        let (Some(pk), Some(chat_pk), Some(cocoa)) = (pk, chat_pk, cocoa) else {
            continue;
        };
        messages.push(RawMessage {
            pk,
            chat_pk,
            cocoa,
            outgoing: flag(from_me),
            from_jid,
            member,
            message_type,
            text,
            media,
            reply_to,
            stanza,
            push,
        });
    }
    Ok(messages)
}

fn read_contacts(
    path: Option<&Path>,
    missing: &mut Vec<&'static Column>,
) -> rusqlite::Result<Vec<(String, Option<String>)>> {
    let Some(path) = path else {
        missing.extend(mapping::CONTACTS_COLUMNS.iter());
        return Ok(Vec::new());
    };
    let conn = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => conn,
        Err(_) => {
            missing.extend(mapping::CONTACTS_COLUMNS.iter());
            return Ok(Vec::new());
        }
    };
    let sql = format!("SELECT * FROM {}", quote(mapping::contacts::TABLE));
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(_) => {
            missing.extend(mapping::CONTACTS_COLUMNS.iter());
            return Ok(Vec::new());
        }
    };
    let names: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let id_at = column_index(&names, mapping::contacts::ZWHATSAPPID);
    let name_at = column_index(&names, mapping::contacts::ZFULLNAME);
    if id_at.is_none() {
        push_contacts_column(missing, mapping::contacts::ZWHATSAPPID);
    }
    if name_at.is_none() {
        push_contacts_column(missing, mapping::contacts::ZFULLNAME);
    }
    let Some(id_at) = id_at else {
        return Ok(Vec::new());
    };
    let mapped = match stmt.query_map([], |row| {
        let name = match name_at {
            Some(index) => row.get::<_, Value>(index)?,
            None => Value::Null,
        };
        Ok((row.get::<_, Value>(id_at)?, name))
    }) {
        Ok(mapped) => mapped,
        Err(_) => {
            mark_contacts_unreadable(missing);
            return Ok(Vec::new());
        }
    };
    let mut rows = Vec::new();
    for row in mapped {
        let (id, name) = match row {
            Ok(pair) => pair,
            Err(_) => {
                mark_contacts_unreadable(missing);
                return Ok(Vec::new());
            }
        };
        let Value::Text(jid) = id else {
            continue;
        };
        let name = match name {
            Value::Null => None,
            Value::Text(text) => Some(text),
            _ => continue,
        };
        rows.push((jid, name));
    }
    Ok(rows)
}

fn mark_contacts_unreadable(missing: &mut Vec<&'static Column>) {
    missing.extend(mapping::CONTACTS_COLUMNS.iter());
}

fn column_index(names: &[String], want: &str) -> Option<usize> {
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(want))
}

fn push_contacts_column(missing: &mut Vec<&'static Column>, name: &str) {
    if let Some(column) = mapping::CONTACTS_COLUMNS
        .iter()
        .find(|column| column.name.eq_ignore_ascii_case(name))
    {
        missing.push(column);
    }
}

fn column_warnings(absent: &[&Column], extra: &[&Column]) -> Vec<String> {
    let mut columns: Vec<&Column> = Vec::with_capacity(absent.len() + extra.len());
    columns.extend(absent.iter().copied());
    columns.extend(extra.iter().copied());
    columns.sort_by(|left, right| {
        left.table
            .as_bytes()
            .cmp(right.table.as_bytes())
            .then(left.name.as_bytes().cmp(right.name.as_bytes()))
    });
    let mut kept: Vec<&Column> = Vec::new();
    let mut warnings = Vec::new();
    for column in columns {
        let seen = kept.iter().any(|earlier| {
            earlier.table.eq_ignore_ascii_case(column.table)
                && earlier.name.eq_ignore_ascii_case(column.name)
        });
        if seen {
            continue;
        }
        kept.push(column);
        warnings.push(schema::warning(column));
    }
    warnings
}
