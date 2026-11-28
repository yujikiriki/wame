//! Contact listing (FR-020).
//!
//! A person is listed when they sent at least one indexed message or they have
//! a direct chat. Group membership alone does not count. A missing name is
//! returned as an empty string and sorts as one. People are ordered by that
//! name in raw byte order, then by jid. The chats on a person are their direct
//! chat, if it is in the index, and every chat they sent a message in. Those
//! chats use the same byte order of name, then id. Each page starts after
//! `after`, the last person of the previous page.
//!
//! The name substring is literal (`%`, `_`, and `\` stay characters) and ignores
//! ASCII case. `lower` leaves other letters unchanged, so `é` and `É` stay distinct.

use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// One indexed chat a contact appears in.
#[derive(Debug, PartialEq)]
pub struct ContactChat {
    pub id: i64,
    pub name: String,
}

/// One person and the indexed chats they appear in.
#[derive(Debug, PartialEq)]
pub struct Contact {
    pub jid: String,
    /// Resolved display name. An SQL `NULL` is an empty string.
    pub name: String,
    pub phone: Option<String>,
    pub chats: Vec<ContactChat>,
}

/// Position of the last person already returned.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub name: String,
    pub jid: String,
}

/// Filters and page position for [`list`].
///
/// `limit: None` asks for 50 people. A larger limit stops at 200.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Substring of the display name. `None` and `""` do not filter.
    /// ASCII case is ignored. Other letters are not folded.
    pub name_substring: Option<String>,
    pub limit: Option<u32>,
    pub after: Option<Key>,
}

/// One page of contacts. `next` is set when another page exists.
#[derive(Debug)]
pub struct Page {
    pub contacts: Vec<Contact>,
    pub next: Option<Key>,
}

/// A contact listing failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::Sqlite(err) = self;
        write!(f, "{err}")
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let Self::Sqlite(err) = self;
        Some(err)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Return the next page of contacts that match `filter`.
pub fn list(conn: &Connection, filter: &Filter) -> Result<Page, Error> {
    let limit = page_limit(filter.limit);
    if limit == 0 {
        return Ok(Page {
            contacts: Vec::new(),
            next: None,
        });
    }
    let mut contacts = read_contacts(conn, filter, limit + 1)?;
    let next = if contacts.len() > limit as usize {
        contacts.pop();
        contacts.last().map(|contact| Key {
            name: contact.name.clone(),
            jid: contact.jid.clone(),
        })
    } else {
        None
    };
    attach_chats(conn, &mut contacts)?;
    Ok(Page { contacts, next })
}

fn page_limit(limit: Option<u32>) -> u32 {
    match limit {
        Some(value) => value.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    }
}

fn read_contacts(conn: &Connection, filter: &Filter, fetch: u32) -> Result<Vec<Contact>, Error> {
    let (sql, params) = statement(filter, fetch);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut contacts = Vec::new();
    while let Some(row) = rows.next()? {
        contacts.push(Contact {
            name: row.get(0)?,
            jid: row.get(1)?,
            phone: row.get(2)?,
            chats: Vec::new(),
        });
    }
    Ok(contacts)
}

fn statement(filter: &Filter, fetch: u32) -> (String, Vec<Value>) {
    let mut sql = String::from(
        "SELECT COALESCE(person.name, ''), person.jid, person.phone \
         FROM person \
         WHERE ( \
             EXISTS (SELECT 1 FROM message WHERE message.sender_jid = person.jid) \
             OR EXISTS ( \
                 SELECT 1 FROM chat \
                 WHERE chat.kind = 'direct' AND chat.jid = person.jid \
             ) \
         ) \
         AND (?1 IS NULL OR ?1 = '' OR instr(lower(COALESCE(person.name, '')), lower(?1)) > 0)",
    );
    let mut params = vec![match &filter.name_substring {
        Some(name) => Value::Text(name.clone()),
        None => Value::Null,
    }];
    if let Some(after) = &filter.after {
        sql.push_str(
            " AND (COALESCE(person.name, '') > ?2 \
             OR (COALESCE(person.name, '') = ?2 AND person.jid > ?3))",
        );
        params.push(Value::Text(after.name.clone()));
        params.push(Value::Text(after.jid.clone()));
    }
    let limit_at = params.len() + 1;
    sql.push_str(" ORDER BY COALESCE(person.name, '') ASC, person.jid ASC LIMIT ?");
    sql.push_str(&limit_at.to_string());
    params.push(Value::Integer(i64::from(fetch)));
    (sql, params)
}

fn attach_chats(conn: &Connection, contacts: &mut [Contact]) -> Result<(), Error> {
    let mut stmt = conn.prepare(
        "SELECT chat.id, chat.name \
         FROM chat \
         WHERE (chat.kind = 'direct' AND chat.jid = ?1) \
            OR chat.id IN (SELECT message.chat_id FROM message WHERE message.sender_jid = ?1) \
         ORDER BY chat.name ASC, chat.id ASC",
    )?;
    for contact in contacts {
        let jid = contact.jid.clone();
        let mut rows = stmt.query([&jid])?;
        while let Some(row) = rows.next()? {
            contact.chats.push(ContactChat {
                id: row.get(0)?,
                name: row.get(1)?,
            });
        }
    }
    Ok(())
}
