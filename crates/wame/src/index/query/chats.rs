//! Chat listing (FR-016).
//!
//! Archived chats stay out unless the caller asks for them. The default order is
//! the newest last-message time first, and a chat with no message sorts last.
//! Name order is raw byte order. Count order is the larger count first. Equal
//! keys break the tie by ascending id. Each page starts after `after`, the last
//! row of the previous page.

use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// `direct`, `group`, or `broadcast`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Direct,
    Group,
    Broadcast,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Broadcast => "broadcast",
        }
    }

    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "direct" => Ok(Self::Direct),
            "group" => Ok(Self::Group),
            "broadcast" => Ok(Self::Broadcast),
            other => Err(Error::Kind(other.to_string())),
        }
    }
}

/// How matching chats are ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    /// Newest `last_msg_ts` first. A missing time sorts last.
    #[default]
    LastMessage,
    /// Display name in byte order.
    Name,
    /// Larger message count first.
    Count,
}

/// Position of the last chat already returned, for the sort that produced it.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    LastMessage { ts: Option<i64>, id: i64 },
    Name { name: String, id: i64 },
    Count { count: i64, id: i64 },
}

impl Key {
    fn from_chat(chat: &Chat, sort: Sort) -> Self {
        match sort {
            Sort::LastMessage => Self::LastMessage {
                ts: chat.last_msg_ts,
                id: chat.id,
            },
            Sort::Name => Self::Name {
                name: chat.name.clone(),
                id: chat.id,
            },
            Sort::Count => Self::Count {
                count: chat.msg_count,
                id: chat.id,
            },
        }
    }
}

/// One indexed chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    pub last_msg_ts: Option<i64>,
    pub msg_count: i64,
    pub archived: bool,
}

/// Filters and page position for [`list`].
///
/// `limit: None` asks for 50 chats. A larger limit stops at 200.
/// `include_archived` defaults to false and `sort` defaults to [`Sort::LastMessage`].
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Substring of the display name. `None` and `""` do not filter.
    /// ASCII case is ignored. Other letters are not folded.
    pub name_substring: Option<String>,
    pub kind: Option<Kind>,
    /// Inclusive lower bound on `last_msg_ts`. A chat with no message is left out.
    pub active_since: Option<i64>,
    pub include_archived: bool,
    pub sort: Sort,
    pub limit: Option<u32>,
    pub after: Option<Key>,
}

/// One page of chats. `next` is set when another page exists.
#[derive(Debug)]
pub struct Page {
    pub chats: Vec<Chat>,
    pub next: Option<Key>,
}

/// A chat listing failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// `after` was produced for a different [`Sort`].
    Cursor,
    /// `chat.kind` is outside the three stored values.
    Kind(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Cursor => write!(f, "cursor does not match this query"),
            Self::Kind(kind) => write!(f, "chat kind {kind} is not direct, group, or broadcast"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Cursor | Self::Kind(_) => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Return the next page of chats that match `filter`.
///
/// The name substring is literal (`%`, `_`, and `\` stay characters) and ignores
/// ASCII case. `lower` leaves other letters unchanged, so `é` and `É` stay distinct.
pub fn list(conn: &Connection, filter: &Filter) -> Result<Page, Error> {
    let limit = page_limit(filter.limit);
    if limit == 0 {
        return Ok(Page {
            chats: Vec::new(),
            next: None,
        });
    }
    let (sql, params) = statement(filter, limit + 1)?;
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut chats = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(2)?;
        let archived: i64 = row.get(5)?;
        chats.push(Chat {
            id: row.get(0)?,
            name: row.get(1)?,
            kind: Kind::parse(&kind)?,
            last_msg_ts: row.get(3)?,
            msg_count: row.get(4)?,
            archived: archived != 0,
        });
    }
    let next = if chats.len() > limit as usize {
        chats.pop();
        chats.last().map(|chat| Key::from_chat(chat, filter.sort))
    } else {
        None
    };
    Ok(Page { chats, next })
}

fn page_limit(limit: Option<u32>) -> u32 {
    match limit {
        Some(value) => value.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    }
}

fn statement(filter: &Filter, fetch: u32) -> Result<(String, Vec<Value>), Error> {
    let mut sql = String::from(
        "SELECT id, name, kind, last_msg_ts, msg_count, archived \
         FROM chat \
         WHERE (?1 IS NULL OR ?1 = '' OR instr(lower(name), lower(?1)) > 0) \
           AND (?2 IS NULL OR kind = ?2) \
           AND (?3 IS NULL OR last_msg_ts >= ?3) \
           AND (?4 = 1 OR archived = 0)",
    );
    let mut params = vec![
        match &filter.name_substring {
            Some(name) => Value::Text(name.clone()),
            None => Value::Null,
        },
        match filter.kind {
            Some(kind) => Value::Text(kind.as_str().to_string()),
            None => Value::Null,
        },
        match filter.active_since {
            Some(ts) => Value::Integer(ts),
            None => Value::Null,
        },
        Value::Integer(i64::from(filter.include_archived)),
    ];
    match (filter.sort, filter.after.as_ref()) {
        (_, None) => {}
        (Sort::LastMessage, Some(Key::LastMessage { ts: Some(ts), id })) => {
            sql.push_str(
                " AND (last_msg_ts IS NULL OR last_msg_ts < ?5 \
                 OR (last_msg_ts = ?5 AND id > ?6))",
            );
            params.push(Value::Integer(*ts));
            params.push(Value::Integer(*id));
        }
        (Sort::LastMessage, Some(Key::LastMessage { ts: None, id })) => {
            sql.push_str(" AND last_msg_ts IS NULL AND id > ?5");
            params.push(Value::Integer(*id));
        }
        (Sort::Name, Some(Key::Name { name, id })) => {
            sql.push_str(" AND (name > ?5 OR (name = ?5 AND id > ?6))");
            params.push(Value::Text(name.clone()));
            params.push(Value::Integer(*id));
        }
        (Sort::Count, Some(Key::Count { count, id })) => {
            sql.push_str(" AND (msg_count < ?5 OR (msg_count = ?5 AND id > ?6))");
            params.push(Value::Integer(*count));
            params.push(Value::Integer(*id));
        }
        (_, Some(_)) => return Err(Error::Cursor),
    }
    let limit_at = params.len() + 1;
    sql.push_str(" ORDER BY ");
    sql.push_str(order_by(filter.sort));
    sql.push_str(" LIMIT ?");
    sql.push_str(&limit_at.to_string());
    params.push(Value::Integer(i64::from(fetch)));
    Ok((sql, params))
}

fn order_by(sort: Sort) -> &'static str {
    match sort {
        Sort::LastMessage => "last_msg_ts DESC NULLS LAST, id ASC",
        Sort::Name => "name ASC, id ASC",
        Sort::Count => "msg_count DESC, id ASC",
    }
}
