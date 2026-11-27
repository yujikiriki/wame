//! Message text search (FR-018).
//!
//! The `MATCH` text is [`crate::index::fts_query::expression`] of the caller's
//! query. Snippets mark hits with `[` and `]` and keep at most 12 tokens.
//! Relevance order is `bm25` ascending (smaller is a better match), then id.
//! Date order is newest timestamp first, then id. `after` is inclusive and
//! `before` is exclusive. Each page starts after `cursor`.

use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, Row, params_from_iter};

use crate::index::chatref;
use crate::index::fts_query;

const DEFAULT_LIMIT: u32 = 20;
const MAX_LIMIT: u32 = 100;

/// A chat id, or a display name resolved by [`chatref::resolve`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatFilter {
    /// Index `chat.id`.
    Id(i64),
    /// Display name. Exact case-insensitive match, otherwise one unique prefix.
    Name(String),
}

/// Who sent the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sender {
    /// Outgoing messages.
    Me,
    /// `message.sender_jid` equals this value.
    Jid(String),
    /// Incoming messages whose `person.name` equals this, ignoring case.
    Name(String),
}

/// `in` is not outgoing. `out` is outgoing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

/// How matching messages are ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rank {
    /// Best `bm25` score first. Equal scores break the tie by ascending id.
    #[default]
    Relevance,
    /// Newest timestamp first. Equal timestamps break the tie by ascending id.
    Date,
}

/// Position of the last hit already returned, for the rank that produced it.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Relevance { rank: f64, id: i64 },
    Date { ts: i64, id: i64 },
}

/// One search hit. `snippet` wraps each matched token in `[` `]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: i64,
    pub chat_id: i64,
    pub chat_name: String,
    pub ts: i64,
    pub outgoing: bool,
    pub sender_jid: Option<String>,
    pub sender_name: Option<String>,
    pub kind: String,
    pub text: Option<String>,
    pub media_name: Option<String>,
    pub media_size: Option<i64>,
    pub reply_to: Option<i64>,
    pub deleted: bool,
    pub snippet: String,
}

/// Filters and page position for [`search`].
///
/// `limit: None` asks for 20 hits. A larger limit stops at 100.
/// `rank` defaults to [`Rank::Relevance`]. An empty `chats` or `kinds` list
/// does not filter. `sender: None` does not filter.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub query: String,
    pub chats: Vec<ChatFilter>,
    pub sender: Option<Sender>,
    /// Inclusive lower bound on `message.ts`.
    pub after: Option<i64>,
    /// Exclusive upper bound on `message.ts`.
    pub before: Option<i64>,
    pub direction: Option<Direction>,
    pub kinds: Vec<String>,
    pub rank: Rank,
    pub limit: Option<u32>,
    pub cursor: Option<Key>,
}

/// One page of hits. `next` is set when another page exists.
#[derive(Debug, PartialEq)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub next: Option<Key>,
}

/// A search failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// `cursor` was produced for a different [`Rank`].
    Cursor,
    /// A chat id or name did not resolve to one chat.
    Chat(chatref::ResolveError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Cursor => write!(f, "cursor does not match this query"),
            Self::Chat(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Chat(err) => Some(err),
            Self::Cursor => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

enum ChosenSender {
    Any,
    Outgoing,
    Jids(Vec<String>),
    None,
}

/// Return the next page of messages whose text matches `filter.query`.
pub fn search(conn: &Connection, filter: &Filter) -> Result<Page, Error> {
    let limit = page_limit(filter.limit);
    if limit == 0 {
        return Ok(empty_page());
    }
    if cursor_mismatch(filter) {
        return Err(Error::Cursor);
    }
    let chat_ids = resolve_chats(conn, &filter.chats)?;
    let sender = choose_sender(conn, filter.sender.as_ref())?;
    if matches!(sender, ChosenSender::None) {
        return Ok(empty_page());
    }
    let (sql, params) = statement(filter, &chat_ids, &sender, limit + 1);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.push(read_hit(row)?);
    }
    let next = if found.len() > limit as usize {
        found.pop();
        found
            .last()
            .map(|(hit, score)| key_from(filter.rank, hit, *score))
    } else {
        None
    };
    Ok(Page {
        hits: found.into_iter().map(|(hit, _)| hit).collect(),
        next,
    })
}

fn empty_page() -> Page {
    Page {
        hits: Vec::new(),
        next: None,
    }
}

fn page_limit(limit: Option<u32>) -> u32 {
    match limit {
        Some(value) => value.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    }
}

fn cursor_mismatch(filter: &Filter) -> bool {
    match (filter.rank, filter.cursor.as_ref()) {
        (_, None)
        | (Rank::Relevance, Some(Key::Relevance { .. }))
        | (Rank::Date, Some(Key::Date { .. })) => false,
        (_, Some(_)) => true,
    }
}

fn resolve_chats(conn: &Connection, selected: &[ChatFilter]) -> Result<Vec<i64>, Error> {
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let chats = load_chats(conn)?;
    let mut ids = Vec::with_capacity(selected.len());
    for item in selected {
        let chat_ref = match item {
            ChatFilter::Id(id) => chatref::ChatRef::Id(*id),
            ChatFilter::Name(name) => chatref::ChatRef::Name(name),
        };
        ids.push(chatref::resolve(&chats, &chat_ref).map_err(Error::Chat)?);
    }
    Ok(ids)
}

fn load_chats(conn: &Connection) -> Result<Vec<(i64, String)>, Error> {
    let mut stmt = conn.prepare("SELECT id, name FROM chat")?;
    let mut rows = stmt.query([])?;
    let mut chats = Vec::new();
    while let Some(row) = rows.next()? {
        chats.push((row.get(0)?, row.get(1)?));
    }
    Ok(chats)
}

fn choose_sender(conn: &Connection, sender: Option<&Sender>) -> Result<ChosenSender, Error> {
    match sender {
        None => Ok(ChosenSender::Any),
        Some(Sender::Me) => Ok(ChosenSender::Outgoing),
        Some(Sender::Jid(jid)) => Ok(ChosenSender::Jids(vec![jid.clone()])),
        Some(Sender::Name(name)) => {
            let wanted = name.to_lowercase();
            let jids: Vec<String> = load_people(conn)?
                .into_iter()
                .filter(|(_, stored)| {
                    stored
                        .as_ref()
                        .is_some_and(|text| text.to_lowercase() == wanted)
                })
                .map(|(jid, _)| jid)
                .collect();
            if jids.is_empty() {
                Ok(ChosenSender::None)
            } else {
                Ok(ChosenSender::Jids(jids))
            }
        }
    }
}

fn load_people(conn: &Connection) -> Result<Vec<(String, Option<String>)>, Error> {
    let mut stmt = conn.prepare("SELECT jid, name FROM person")?;
    let mut rows = stmt.query([])?;
    let mut people = Vec::new();
    while let Some(row) = rows.next()? {
        people.push((row.get(0)?, row.get(1)?));
    }
    Ok(people)
}

fn statement(
    filter: &Filter,
    chat_ids: &[i64],
    sender: &ChosenSender,
    fetch: u32,
) -> (String, Vec<Value>) {
    let mut sql = String::from(
        "SELECT id, chat_id, chat_name, ts, sender_jid, sender_name, outgoing, kind, \
         text, media_name, media_size, reply_to, deleted, snippet, score \
         FROM ( \
         SELECT message.id AS id, message.chat_id AS chat_id, chat.name AS chat_name, \
                message.ts AS ts, message.sender_jid AS sender_jid, person.name AS sender_name, \
                message.outgoing AS outgoing, message.kind AS kind, message.text AS text, \
                message.media_name AS media_name, message.media_size AS media_size, \
                message.reply_to AS reply_to, message.deleted AS deleted, \
                snippet(message_fts, 0, '[', ']', '…', 12) AS snippet, \
                bm25(message_fts) AS score \
         FROM message_fts \
         JOIN message ON message.id = message_fts.rowid \
         JOIN chat ON chat.id = message.chat_id \
         LEFT JOIN person ON person.jid = message.sender_jid \
         WHERE message_fts MATCH ?",
    );
    let mut params = vec![Value::Text(fts_query::expression(&filter.query))];
    if !chat_ids.is_empty() {
        let values: Vec<Value> = chat_ids.iter().copied().map(Value::Integer).collect();
        sql.push_str(" AND message.chat_id");
        push_in(&mut sql, &mut params, &values);
    }
    if let Some(ts) = filter.after {
        sql.push_str(" AND message.ts >= ?");
        params.push(Value::Integer(ts));
    }
    if let Some(ts) = filter.before {
        sql.push_str(" AND message.ts < ?");
        params.push(Value::Integer(ts));
    }
    match filter.direction {
        Some(Direction::In) => sql.push_str(" AND message.outgoing = 0"),
        Some(Direction::Out) => sql.push_str(" AND message.outgoing = 1"),
        None => {}
    }
    if !filter.kinds.is_empty() {
        let values: Vec<Value> = filter.kinds.iter().cloned().map(Value::Text).collect();
        sql.push_str(" AND message.kind");
        push_in(&mut sql, &mut params, &values);
    }
    match sender {
        ChosenSender::Any | ChosenSender::None => {}
        ChosenSender::Outgoing => sql.push_str(" AND message.outgoing = 1"),
        ChosenSender::Jids(jids) => {
            let values: Vec<Value> = jids.iter().cloned().map(Value::Text).collect();
            sql.push_str(" AND message.sender_jid");
            push_in(&mut sql, &mut params, &values);
        }
    }
    sql.push_str(") ");
    match (filter.rank, filter.cursor.as_ref()) {
        (Rank::Relevance, Some(Key::Relevance { rank, id })) => {
            sql.push_str("WHERE (score > ? OR (score = ? AND id > ?)) ");
            params.push(Value::Real(*rank));
            params.push(Value::Real(*rank));
            params.push(Value::Integer(*id));
        }
        (Rank::Date, Some(Key::Date { ts, id })) => {
            sql.push_str("WHERE (ts < ? OR (ts = ? AND id > ?)) ");
            params.push(Value::Integer(*ts));
            params.push(Value::Integer(*ts));
            params.push(Value::Integer(*id));
        }
        _ => {}
    }
    sql.push_str(match filter.rank {
        Rank::Relevance => "ORDER BY score ASC, id ASC LIMIT ?",
        Rank::Date => "ORDER BY ts DESC, id ASC LIMIT ?",
    });
    params.push(Value::Integer(i64::from(fetch)));
    (sql, params)
}

fn push_in(sql: &mut String, params: &mut Vec<Value>, values: &[Value]) {
    sql.push_str(" IN (");
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            sql.push_str(", ");
        }
        sql.push('?');
        params.push(value.clone());
    }
    sql.push(')');
}

fn read_hit(row: &Row<'_>) -> rusqlite::Result<(Hit, f64)> {
    let outgoing: i64 = row.get(6)?;
    let deleted: i64 = row.get(12)?;
    let snippet: Option<String> = row.get(13)?;
    let score: f64 = row.get(14)?;
    let hit = Hit {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        chat_name: row.get(2)?,
        ts: row.get(3)?,
        sender_jid: row.get(4)?,
        sender_name: row.get(5)?,
        outgoing: outgoing != 0,
        kind: row.get(7)?,
        text: row.get(8)?,
        media_name: row.get(9)?,
        media_size: row.get(10)?,
        reply_to: row.get(11)?,
        deleted: deleted != 0,
        snippet: snippet.unwrap_or_default(),
    };
    Ok((hit, score))
}

fn key_from(rank: Rank, hit: &Hit, score: f64) -> Key {
    match rank {
        Rank::Relevance => Key::Relevance {
            rank: score,
            id: hit.id,
        },
        Rank::Date => Key::Date {
            ts: hit.ts,
            id: hit.id,
        },
    }
}
