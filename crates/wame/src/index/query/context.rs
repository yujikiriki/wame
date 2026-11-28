//! Messages around one anchor in its chat (FR-019, FR-025).
//!
//! The window is that message, plus up to `before` earlier messages and `after`
//! later messages from the same chat. Order is `(message.ts, message.id)`
//! ascending. Counts default to 5 and stop at 50. An id that is not indexed is
//! [`Error::Unknown`]. Times are [`crate::index::time::to_iso`].

use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, params_from_iter};

use super::messages::{Direction, Media, Message, Sender};
use crate::index::time::to_iso;

const DEFAULT_COUNT: u32 = 5;
const MAX_COUNT: u32 = 50;

const EARLIER: &str = "\
WHERE m.chat_id = ?1 \
  AND (m.ts < ?2 OR (m.ts = ?2 AND m.id < ?3)) \
ORDER BY m.ts DESC, m.id DESC \
LIMIT ?4";

const LATER: &str = "\
WHERE m.chat_id = ?1 \
  AND (m.ts > ?2 OR (m.ts = ?2 AND m.id > ?3)) \
ORDER BY m.ts ASC, m.id ASC \
LIMIT ?4";

/// Which message is the anchor, and how many messages to take on each side.
///
/// `before: None` and `after: None` ask for 5 messages on that side. A larger
/// count stops at 50.
#[derive(Debug)]
pub struct Query {
    pub message_id: i64,
    /// Messages strictly before the anchor in `(ts, id)` order.
    pub before: Option<u32>,
    /// Messages strictly after the anchor in `(ts, id)` order.
    pub after: Option<u32>,
}

/// The anchor and its surrounding messages, oldest `(ts, id)` first.
#[derive(Debug)]
pub struct Window {
    pub anchor_id: i64,
    pub messages: Vec<Message>,
}

/// A context query failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// No indexed message has this id.
    Unknown(i64),
    /// A stored time could not be rendered as ISO 8601.
    Time(time::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Unknown(id) => write!(f, "no indexed message has id {id}"),
            Self::Time(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Time(err) => Some(err),
            Self::Unknown(_) => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<time::Error> for Error {
    fn from(err: time::Error) -> Self {
        Self::Time(err)
    }
}

struct Selected {
    id: i64,
    chat_id: i64,
    chat_name: String,
    ts: i64,
    outgoing: i64,
    sender_jid: Option<String>,
    person_name: Option<String>,
    kind: String,
    text: Option<String>,
    media_name: Option<String>,
    media_size: Option<i64>,
    reply_to: Option<i64>,
    deleted: i64,
}

/// Return the anchor and up to `before` / `after` messages from its chat.
///
/// Other chats are not included. The anchor is included in
/// [`Window::messages`]. `before` of 0 and `after` of 0 return the anchor alone.
pub fn get(conn: &Connection, query: &Query) -> Result<Window, Error> {
    let Some(anchor) = anchor_row(conn, query.message_id)? else {
        return Err(Error::Unknown(query.message_id));
    };
    let before = radius(query.before);
    let after = radius(query.after);
    let chat_id = anchor.chat_id;
    let ts = anchor.ts;
    let anchor_id = anchor.id;
    let mut selected = Vec::new();
    if before > 0 {
        let mut earlier = side_rows(conn, EARLIER, chat_id, ts, anchor_id, before)?;
        earlier.reverse();
        selected.extend(earlier);
    }
    selected.push(anchor);
    if after > 0 {
        selected.extend(side_rows(conn, LATER, chat_id, ts, anchor_id, after)?);
    }
    let mut messages = Vec::with_capacity(selected.len());
    for row in selected {
        messages.push(into_message(row)?);
    }
    Ok(Window {
        anchor_id,
        messages,
    })
}

fn radius(count: Option<u32>) -> u32 {
    match count {
        Some(count) => count.min(MAX_COUNT),
        None => DEFAULT_COUNT,
    }
}

fn anchor_row(conn: &Connection, id: i64) -> Result<Option<Selected>, Error> {
    let sql = select_sql("WHERE m.id = ?1");
    Ok(conn.query_row(&sql, (id,), read_row).optional()?)
}

fn side_rows(
    conn: &Connection,
    tail: &str,
    chat_id: i64,
    ts: i64,
    id: i64,
    limit: u32,
) -> Result<Vec<Selected>, Error> {
    fetch(
        conn,
        tail,
        vec![
            Value::Integer(chat_id),
            Value::Integer(ts),
            Value::Integer(id),
            Value::Integer(i64::from(limit)),
        ],
    )
}

fn fetch(conn: &Connection, tail: &str, params: Vec<Value>) -> Result<Vec<Selected>, Error> {
    let sql = select_sql(tail);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut selected = Vec::new();
    while let Some(row) = rows.next()? {
        selected.push(read_row(row)?);
    }
    Ok(selected)
}

fn select_sql(tail: &str) -> String {
    format!(
        "SELECT m.id, m.chat_id, c.name, m.ts, m.outgoing, m.sender_jid, p.name, \
                m.kind, m.text, m.media_name, m.media_size, m.reply_to, m.deleted \
         FROM message AS m \
         JOIN chat AS c ON c.id = m.chat_id \
         LEFT JOIN person AS p ON p.jid = m.sender_jid \
         {tail}"
    )
}

fn read_row(row: &Row<'_>) -> Result<Selected, rusqlite::Error> {
    Ok(Selected {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        chat_name: row.get(2)?,
        ts: row.get(3)?,
        outgoing: row.get(4)?,
        sender_jid: row.get(5)?,
        person_name: row.get(6)?,
        kind: row.get(7)?,
        text: row.get(8)?,
        media_name: row.get(9)?,
        media_size: row.get(10)?,
        reply_to: row.get(11)?,
        deleted: row.get(12)?,
    })
}

fn into_message(row: Selected) -> Result<Message, Error> {
    let outgoing = row.outgoing != 0;
    let sender = if outgoing {
        Sender::Me
    } else {
        Sender::Other {
            name: row.person_name,
            jid: row.sender_jid.unwrap_or_default(),
        }
    };
    let media = match (row.media_name, row.media_size) {
        (None, None) => None,
        (name, size) => Some(Media { name, size }),
    };
    Ok(Message {
        id: row.id,
        chat_id: row.chat_id,
        chat_name: row.chat_name,
        ts: to_iso(row.ts)?,
        sender,
        direction: if outgoing {
            Direction::Out
        } else {
            Direction::In
        },
        kind: row.kind,
        text: row.text,
        media,
        reply_to: row.reply_to,
        deleted: row.deleted != 0,
    })
}
