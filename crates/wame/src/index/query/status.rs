//! Sync status of an open index (FR-022).
//!
//! `meta.scope` is never read. Stored warnings come back in stored order.
//! Age is measured against the caller's clock.

use std::fmt;

use rusqlite::Connection;

use crate::index::time::to_iso;

/// Last sync, indexed message span, counts, age, and stored warnings.
///
/// Timestamp strings are ISO 8601 with a numeric offset. `index_age_seconds`
/// is `None` when `meta` has no `last_sync_unix`.
#[derive(Debug, PartialEq)]
pub struct Status {
    pub last_sync_at: Option<String>,
    pub newest_message_at: Option<String>,
    pub oldest_message_at: Option<String>,
    pub chats: i64,
    pub messages: i64,
    pub index_age_seconds: Option<i64>,
    pub warnings: Vec<String>,
}

/// Reading sync status failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// A stored Unix time could not be rendered as ISO 8601.
    Time(time::Error),
    /// `meta.last_sync_unix` is present and is not a decimal integer.
    LastSync(String),
    /// `meta.warnings` is present and is not a JSON array of strings.
    Warnings(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Time(err) => write!(f, "{err}"),
            Self::LastSync(value) => write!(f, "last_sync_unix is not an integer ({value})"),
            Self::Warnings(err) => write!(f, "warnings are not a JSON array of strings ({err})"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Time(err) => Some(err),
            Self::LastSync(_) | Self::Warnings(_) => None,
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

/// Return last sync, the indexed message span, counts, age, and stored warnings.
///
/// `now_unix` is the clock the age is measured against. A missing `warnings`
/// key is an empty list. Age is `0` when `now_unix` is earlier than the stored
/// sync. `meta.scope` is not read.
pub fn get(conn: &Connection, now_unix: i64) -> Result<Status, Error> {
    let (last_sync_at, index_age_seconds) = sync_clock(conn, now_unix)?;
    let warnings = stored_warnings(conn)?;
    let (chats, messages, oldest, newest) = span_and_counts(conn)?;
    Ok(Status {
        last_sync_at,
        newest_message_at: newest.map(to_iso).transpose()?,
        oldest_message_at: oldest.map(to_iso).transpose()?,
        chats,
        messages,
        index_age_seconds,
        warnings,
    })
}

fn sync_clock(conn: &Connection, now_unix: i64) -> Result<(Option<String>, Option<i64>), Error> {
    let Some(raw) = meta_value(conn, "last_sync_unix")? else {
        return Ok((None, None));
    };
    let synced = raw.parse::<i64>().map_err(|_| Error::LastSync(raw))?;
    let age = now_unix.saturating_sub(synced).max(0);
    Ok((Some(to_iso(synced)?), Some(age)))
}

fn stored_warnings(conn: &Connection) -> Result<Vec<String>, Error> {
    let Some(raw) = meta_value(conn, "warnings")? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(&raw).map_err(|err| Error::Warnings(err.to_string()))
}

fn span_and_counts(conn: &Connection) -> Result<(i64, i64, Option<i64>, Option<i64>), Error> {
    conn.query_row(
        "SELECT \
            (SELECT COUNT(*) FROM chat), \
            (SELECT COUNT(*) FROM message), \
            (SELECT MIN(ts) FROM message), \
            (SELECT MAX(ts) FROM message)",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        },
    )
    .map_err(Error::from)
}

fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>, Error> {
    match conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    }) {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(err) => Err(err.into()),
    }
}
