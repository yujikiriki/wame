//! `wa-mcp chats` and `wa-mcp search`.
//!
//! The rows are the same ones as `list_chats` and `search_messages`. The CLI
//! is not paged by the caller, so every matching page is printed. `--json`
//! writes one object per line in the tool shapes. Otherwise the rows are a table.

use std::fs;
use std::io::{self, Write};

use anyhow::{Result, bail};
use comfy_table::Table;
use rusqlite::Connection;
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use super::paths;
use crate::index::query::{chats, search};
use crate::index::{self, time};

pub enum Args {
    Chats {
        query: Option<String>,
        json: bool,
    },
    Search {
        query: String,
        chat: Option<String>,
        after: Option<String>,
        before: Option<String>,
        json: bool,
    },
}

pub fn run(args: Args) -> Result<()> {
    match args {
        Args::Chats { query, json } => list_chats(query, json),
        Args::Search {
            query,
            chat,
            after,
            before,
            json,
        } => search_messages(query, chat, after, before, json),
    }
}

fn list_chats(query: Option<String>, json: bool) -> Result<()> {
    let conn = open_index()?;
    let found = all_chats(&conn, query)?;
    if json {
        let mut rows = Vec::with_capacity(found.len());
        for chat in found {
            rows.push(ChatOut::from_chat(chat)?);
        }
        write_json(&rows)
    } else {
        let mut rows = Vec::with_capacity(found.len());
        for chat in found {
            rows.push(chat_cells(&chat)?);
        }
        write_table(
            &[
                "id",
                "name",
                "kind",
                "last_message_at",
                "message_count",
                "archived",
            ],
            &rows,
        )
    }
}

fn search_messages(
    query: String,
    chat: Option<String>,
    after: Option<String>,
    before: Option<String>,
    json: bool,
) -> Result<()> {
    let conn = open_index()?;
    let after = bound("after", after)?;
    let before = bound("before", before)?;
    let found = all_hits(&conn, query, chat, after, before)?;
    if json {
        let mut rows = Vec::with_capacity(found.len());
        for hit in found {
            rows.push(HitOut::from_hit(hit)?);
        }
        write_json(&rows)
    } else {
        let mut rows = Vec::with_capacity(found.len());
        for hit in found {
            rows.push(hit_cells(&hit)?);
        }
        write_table(
            &["ts", "chat", "sender", "direction", "kind", "snippet"],
            &rows,
        )
    }
}

fn open_index() -> Result<Connection> {
    let path =
        paths::index_path().map_err(|err| anyhow::anyhow!("{}", unreadable(&err.to_string())))?;
    if index_missing(&path)? {
        bail!("The index has not been built yet. Run: wa-mcp sync");
    }
    index::open_read_only(&path).map_err(explain_open)
}

fn index_missing(path: &std::path::Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(!meta.is_file() || meta.len() == 0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => bail!("{}", unreadable(&err.to_string())),
    }
}

fn explain_open(err: index::OpenError) -> anyhow::Error {
    match err {
        index::OpenError::SchemaVersion { .. } | index::OpenError::SchemaMissing => {
            anyhow::anyhow!("{err}")
        }
        index::OpenError::Sqlite(err) => anyhow::anyhow!("{}", unreadable(&err.to_string())),
        index::OpenError::Io(err) => anyhow::anyhow!("{}", unreadable(&err.to_string())),
    }
}

fn explain_chats(err: chats::Error) -> anyhow::Error {
    match err {
        chats::Error::Sqlite(err) => anyhow::anyhow!("{}", unreadable(&err.to_string())),
        other => anyhow::anyhow!("{other}"),
    }
}

fn explain_search(err: search::Error) -> anyhow::Error {
    match err {
        search::Error::Sqlite(err) => anyhow::anyhow!("{}", unreadable(&err.to_string())),
        other => anyhow::anyhow!("{other}"),
    }
}

fn unreadable(detail: &str) -> String {
    format!(
        "The index is unreadable ({}). Run: wa-mcp sync --full",
        strip_paths(detail)
    )
}

fn strip_paths(detail: &str) -> String {
    let mut kept = Vec::new();
    for word in detail.split_whitespace() {
        let bare = word
            .trim_matches(|ch: char| matches!(ch, ':' | ',' | ';' | '(' | ')' | '"' | '\'' | '.'));
        if bare.contains('/') || bare.contains('\\') {
            continue;
        }
        if !word.is_empty() {
            kept.push(word);
        }
    }
    kept.join(" ")
}

fn bound(flag: &str, value: Option<String>) -> Result<Option<i64>> {
    value
        .map(|text| {
            time::parse(&text)
                .map_err(|_| anyhow::anyhow!("{flag} must be YYYY-MM-DD or an ISO 8601 timestamp"))
        })
        .transpose()
}

fn all_chats(conn: &Connection, query: Option<String>) -> Result<Vec<chats::Chat>> {
    let mut filter = chats::Filter {
        name_substring: query,
        limit: Some(u32::MAX),
        ..chats::Filter::default()
    };
    let mut found = Vec::new();
    loop {
        let page = chats::list(conn, &filter).map_err(explain_chats)?;
        let next = page.next;
        found.extend(page.chats);
        match next {
            Some(key) => filter.after = Some(key),
            None => return Ok(found),
        }
    }
}

fn all_hits(
    conn: &Connection,
    query: String,
    chat: Option<String>,
    after: Option<i64>,
    before: Option<i64>,
) -> Result<Vec<search::Hit>> {
    let chats = chat.into_iter().map(chat_filter).collect();
    let mut filter = search::Filter {
        query,
        chats,
        after,
        before,
        limit: Some(u32::MAX),
        ..search::Filter::default()
    };
    let mut found = Vec::new();
    loop {
        let page = search::search(conn, &filter).map_err(explain_search)?;
        let next = page.next;
        found.extend(page.hits);
        match next {
            Some(key) => filter.cursor = Some(key),
            None => return Ok(found),
        }
    }
}

fn chat_filter(value: String) -> search::ChatFilter {
    match value.parse::<i64>() {
        Ok(id) if id.to_string() == value => search::ChatFilter::Id(id),
        _ => search::ChatFilter::Name(value),
    }
}

fn chat_cells(chat: &chats::Chat) -> Result<Vec<String>> {
    let last = match chat.last_msg_ts {
        Some(ts) => iso(ts)?,
        None => String::new(),
    };
    Ok(vec![
        chat.id.to_string(),
        plain(&chat.name),
        plain(kind_name(chat.kind)),
        last,
        chat.msg_count.to_string(),
        chat.archived.to_string(),
    ])
}

fn hit_cells(hit: &search::Hit) -> Result<Vec<String>> {
    Ok(vec![
        iso(hit.ts)?,
        plain(&hit.chat_name),
        plain(&sender_label(hit)),
        direction(hit.outgoing).to_string(),
        plain(&hit.kind),
        plain(&hit.snippet),
    ])
}

fn plain(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch == '\n' || !ch.is_control() {
                ch
            } else {
                '\u{FFFD}'
            }
        })
        .collect()
}

fn kind_name(kind: chats::Kind) -> &'static str {
    match kind {
        chats::Kind::Direct => "direct",
        chats::Kind::Group => "group",
        chats::Kind::Broadcast => "broadcast",
    }
}

fn direction(outgoing: bool) -> &'static str {
    if outgoing { "out" } else { "in" }
}

fn sender_label(hit: &search::Hit) -> String {
    if hit.outgoing {
        "me".to_string()
    } else {
        hit.sender_name
            .clone()
            .or_else(|| hit.sender_jid.clone())
            .unwrap_or_default()
    }
}

fn iso(ts: i64) -> Result<String> {
    time::to_iso(ts).map_err(|err| anyhow::anyhow!("could not format timestamp {ts}: {err}"))
}

fn write_table(header: &[&str], rows: &[Vec<String>]) -> Result<()> {
    let mut table = Table::new();
    table.set_header(header.to_vec());
    for row in rows {
        table.add_row(row);
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{table}")?;
    Ok(())
}

fn write_json<T: Serialize>(values: &[T]) -> Result<()> {
    let mut out = io::stdout().lock();
    for value in values {
        serde_json::to_writer(&mut out, value)?;
        writeln!(out)?;
    }
    Ok(())
}

#[derive(Serialize)]
struct ChatOut {
    id: i64,
    name: String,
    kind: &'static str,
    last_message_at: Option<String>,
    message_count: i64,
    archived: bool,
}

impl ChatOut {
    fn from_chat(chat: chats::Chat) -> Result<Self> {
        let last_message_at = chat.last_msg_ts.map(iso).transpose()?;
        Ok(Self {
            id: chat.id,
            name: chat.name,
            kind: kind_name(chat.kind),
            last_message_at,
            message_count: chat.msg_count,
            archived: chat.archived,
        })
    }
}

#[derive(Serialize)]
struct HitOut {
    message: MessageOut,
    snippet: String,
}

impl HitOut {
    fn from_hit(hit: search::Hit) -> Result<Self> {
        let message = MessageOut::from_hit(&hit)?;
        Ok(Self {
            message,
            snippet: hit.snippet,
        })
    }
}

#[derive(Serialize)]
struct MessageOut {
    id: i64,
    chat_id: i64,
    chat_name: String,
    ts: String,
    sender: SenderOut,
    direction: &'static str,
    kind: String,
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media: Option<MediaOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<i64>,
    #[serde(skip_serializing_if = "skip_deleted")]
    deleted: bool,
}

impl MessageOut {
    fn from_hit(hit: &search::Hit) -> Result<Self> {
        let media = if hit.media_name.is_none() && hit.media_size.is_none() {
            None
        } else {
            Some(MediaOut {
                name: hit.media_name.clone(),
                size: hit.media_size,
            })
        };
        Ok(Self {
            id: hit.id,
            chat_id: hit.chat_id,
            chat_name: hit.chat_name.clone(),
            ts: iso(hit.ts)?,
            sender: SenderOut::from_hit(hit),
            direction: direction(hit.outgoing),
            kind: hit.kind.clone(),
            text: hit.text.clone(),
            media,
            reply_to: hit.reply_to,
            deleted: hit.deleted,
        })
    }
}

#[derive(Serialize)]
struct MediaOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<i64>,
}

enum SenderOut {
    Me,
    Person { name: Option<String>, jid: String },
}

impl SenderOut {
    fn from_hit(hit: &search::Hit) -> Self {
        if hit.outgoing {
            Self::Me
        } else {
            Self::Person {
                name: hit.sender_name.clone(),
                jid: hit.sender_jid.clone().unwrap_or_default(),
            }
        }
    }
}

impl Serialize for SenderOut {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Me => serializer.serialize_str("me"),
            Self::Person { name, jid } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("name", name)?;
                map.serialize_entry("jid", jid)?;
                map.end()
            }
        }
    }
}

fn skip_deleted(deleted: &bool) -> bool {
    !*deleted
}
