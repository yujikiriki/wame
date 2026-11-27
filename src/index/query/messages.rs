//! One chat's messages (FR-017, FR-024, FR-025).
//!
//! `after` is an inclusive Unix second and `before` is exclusive. Times in the
//! result are `index::time::to_iso` (numeric offset, never `Z`). Equal times
//! break the tie on id in the same direction as time, so descending order is
//! the reverse of ascending order. Each page starts after `cursor`.

use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, Row, params_from_iter};

use crate::index::chatref::{self, ChatRef};
use crate::index::time::to_iso;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// `in` or `out`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    In,
    Out,
}

/// Chronological order, or the reverse.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Order {
    /// Oldest time first. A smaller id comes first when times are equal.
    #[default]
    Asc,
    /// Newest time first. A larger id comes first when times are equal.
    Desc,
}

/// Who sent the messages to keep.
#[derive(Clone, Debug, PartialEq)]
pub enum SenderFilter {
    /// Outgoing messages.
    Me,
    /// `message.sender_jid` equal to this address.
    Jid(String),
    /// `person.name` equal to this name under Unicode `to_lowercase`.
    ///
    /// Every person with that folded name is included. No such person yields
    /// an empty page.
    Name(String),
}

/// Position of the last message already returned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub order: Order,
    pub ts: i64,
    pub id: i64,
}

/// File name and size when the message has either.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub name: Option<String>,
    pub size: Option<i64>,
}

/// `"me"` for an outgoing message, otherwise the sender address and name.
#[derive(Clone, Debug, PartialEq)]
pub enum Sender {
    Me,
    Other { name: Option<String>, jid: String },
}

/// One indexed message. `ts` is ISO 8601 with a numeric offset.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: i64,
    pub chat_id: i64,
    pub chat_name: String,
    pub ts: String,
    pub sender: Sender,
    pub direction: Direction,
    pub kind: String,
    pub text: Option<String>,
    pub media: Option<Media>,
    pub reply_to: Option<i64>,
    pub deleted: bool,
}

/// Filters and page position for [`list`].
///
/// `limit: None` asks for 50 messages. A larger limit stops at 200.
/// `order` defaults to [`Order::Asc`].
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Inclusive lower bound on `message.ts`.
    pub after: Option<i64>,
    /// Exclusive upper bound on `message.ts`.
    pub before: Option<i64>,
    pub sender: Option<SenderFilter>,
    pub direction: Option<Direction>,
    pub order: Order,
    pub limit: Option<u32>,
    /// Last message already returned. Its `order` must match [`Self::order`].
    pub cursor: Option<Key>,
}

/// One page of messages. `next` is set when another page exists.
#[derive(Debug)]
pub struct Page {
    pub messages: Vec<Message>,
    pub next: Option<Key>,
}

/// A message listing failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// `cursor` was produced for a different [`Order`].
    Cursor,
    /// The chat id or name did not resolve to one chat.
    Chat(chatref::ResolveError),
    /// A stored time could not be rendered as ISO 8601.
    Time(time::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Cursor => write!(f, "cursor does not match this query"),
            Self::Chat(err) => write!(f, "{err}"),
            Self::Time(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Chat(err) => Some(err),
            Self::Time(err) => Some(err),
            Self::Cursor => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<chatref::ResolveError> for Error {
    fn from(err: chatref::ResolveError) -> Self {
        Self::Chat(err)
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

/// Return the next page of messages in `chat` that match `filter`.
///
/// `chat` is resolved with [`chatref::resolve`]. A name filter keeps messages
/// whose sender jid belongs to a person with the same `to_lowercase` name.
/// No such person yields an empty page. [`SenderFilter::Me`] keeps outgoing
/// messages.
pub fn list(conn: &Connection, chat: &ChatRef<'_>, filter: &Filter) -> Result<Page, Error> {
    let chats = chat_rows(conn)?;
    let chat_id = chatref::resolve(&chats, chat)?;
    if let Some(key) = filter.cursor
        && key.order != filter.order
    {
        return Err(Error::Cursor);
    }
    let limit = page_limit(filter.limit);
    if limit == 0 {
        return Ok(Page {
            messages: Vec::new(),
            next: None,
        });
    }
    let name_jids = match &filter.sender {
        Some(SenderFilter::Name(name)) => {
            let jids = jids_for_name(conn, name)?;
            if jids.is_empty() {
                return Ok(Page {
                    messages: Vec::new(),
                    next: None,
                });
            }
            jids
        }
        _ => Vec::new(),
    };
    let (sql, params) = statement(chat_id, filter, &name_jids, limit + 1);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut selected = Vec::new();
    while let Some(row) = rows.next()? {
        selected.push(read_row(row)?);
    }
    let next = if selected.len() > limit as usize {
        selected.pop();
        selected.last().map(|row| Key {
            order: filter.order,
            ts: row.ts,
            id: row.id,
        })
    } else {
        None
    };
    let mut messages = Vec::with_capacity(selected.len());
    for row in selected {
        messages.push(into_message(row)?);
    }
    Ok(Page { messages, next })
}

fn chat_rows(conn: &Connection) -> Result<Vec<(i64, String)>, Error> {
    let mut stmt = conn.prepare("SELECT id, name FROM chat")?;
    let mut rows = stmt.query([])?;
    let mut chats = Vec::new();
    while let Some(row) = rows.next()? {
        chats.push((row.get(0)?, row.get(1)?));
    }
    Ok(chats)
}

fn page_limit(limit: Option<u32>) -> u32 {
    match limit {
        Some(value) => value.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    }
}

fn jids_for_name(conn: &Connection, wanted: &str) -> Result<Vec<String>, Error> {
    let folded = wanted.to_lowercase();
    let mut stmt = conn.prepare("SELECT jid, name FROM person")?;
    let mut rows = stmt.query([])?;
    let mut jids = Vec::new();
    while let Some(row) = rows.next()? {
        let jid: String = row.get(0)?;
        let name: Option<String> = row.get(1)?;
        if name.is_some_and(|stored| stored.to_lowercase() == folded) {
            jids.push(jid);
        }
    }
    Ok(jids)
}

fn statement(
    chat_id: i64,
    filter: &Filter,
    name_jids: &[String],
    fetch: u32,
) -> (String, Vec<Value>) {
    let mut sql = String::from(
        "SELECT m.id, m.chat_id, c.name, m.ts, m.outgoing, m.sender_jid, p.name, \
                m.kind, m.text, m.media_name, m.media_size, m.reply_to, m.deleted \
         FROM message AS m \
         JOIN chat AS c ON c.id = m.chat_id \
         LEFT JOIN person AS p ON p.jid = m.sender_jid \
         WHERE m.chat_id = ?1 \
           AND (?2 IS NULL OR m.ts >= ?2) \
           AND (?3 IS NULL OR m.ts < ?3)",
    );
    let mut params = vec![
        Value::Integer(chat_id),
        match filter.after {
            Some(ts) => Value::Integer(ts),
            None => Value::Null,
        },
        match filter.before {
            Some(ts) => Value::Integer(ts),
            None => Value::Null,
        },
    ];
    match &filter.sender {
        None => {}
        Some(SenderFilter::Me) => sql.push_str(" AND m.outgoing != 0"),
        Some(SenderFilter::Jid(jid)) => {
            let at = params.len() + 1;
            sql.push_str(" AND m.sender_jid = ?");
            sql.push_str(&at.to_string());
            params.push(Value::Text(jid.clone()));
        }
        Some(SenderFilter::Name(_)) => {
            sql.push_str(" AND m.sender_jid IN (");
            for (index, jid) in name_jids.iter().enumerate() {
                if index > 0 {
                    sql.push_str(", ");
                }
                let at = params.len() + 1;
                sql.push('?');
                sql.push_str(&at.to_string());
                params.push(Value::Text(jid.clone()));
            }
            sql.push(')');
        }
    }
    match filter.direction {
        None => {}
        Some(Direction::In) => sql.push_str(" AND m.outgoing = 0"),
        Some(Direction::Out) => sql.push_str(" AND m.outgoing != 0"),
    }
    if let Some(key) = filter.cursor {
        let ts_at = params.len() + 1;
        let id_at = ts_at + 1;
        let compare = match filter.order {
            Order::Asc => ">",
            Order::Desc => "<",
        };
        sql.push_str(&format!(
            " AND (m.ts {compare} ?{ts_at} OR (m.ts = ?{ts_at} AND m.id {compare} ?{id_at}))"
        ));
        params.push(Value::Integer(key.ts));
        params.push(Value::Integer(key.id));
    }
    let limit_at = params.len() + 1;
    sql.push_str(" ORDER BY m.ts ");
    sql.push_str(match filter.order {
        Order::Asc => "ASC, m.id ASC",
        Order::Desc => "DESC, m.id DESC",
    });
    sql.push_str(" LIMIT ?");
    sql.push_str(&limit_at.to_string());
    params.push(Value::Integer(i64::from(fetch)));
    (sql, params)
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
