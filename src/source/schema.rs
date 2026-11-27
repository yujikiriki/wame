//! Schema guard for one ChatStorage connection (FR-003).
//!
//! [`check`] reads `PRAGMA table_info` for each mapped table. A missing table
//! yields no columns, and a view is visible the same way. Names match with
//! ASCII case-insensitivity. Missing required columns are
//! [`Error::MissingRequired`]: each item is `TABLE.COLUMN` from the mapping,
//! ordered by the table name's bytes, then the column name's bytes. Missing
//! optional columns are the mapping values themselves, in that same order.
//! [`warning`] formats one of them. ContactsV2 and the preferences plist are
//! separate files; this guard only inspects the connection it is given.

use std::cmp::Ordering;
use std::fmt;

use rusqlite::Connection;

use crate::source::mapping::{self, Column};

/// Failure of [`check`].
#[derive(Debug)]
pub enum Error {
    /// Required columns absent from the database, as `TABLE.COLUMN`.
    MissingRequired(Vec<String>),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRequired(missing) => {
                write!(
                    formatter,
                    "missing required columns: {}",
                    missing.join(", ")
                )
            }
            Self::Sqlite(err) => write!(formatter, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::MissingRequired(_) => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Warning text for one missing optional column.
pub fn warning(column: &Column) -> String {
    format!("missing optional column {}.{}", column.table, column.name)
}

/// Missing required columns are an error. Missing optional columns are the
/// mapping entries that were not found.
///
/// When any required column is missing, optional columns are not returned.
pub fn check(conn: &Connection) -> Result<Vec<&'static Column>, Error> {
    let missing_required = missing_required(conn)?;
    if !missing_required.is_empty() {
        return Err(Error::MissingRequired(missing_required));
    }
    let mut absent = Vec::new();
    for column in mapping::OPTIONAL {
        if !column_present(conn, column)? {
            absent.push(column);
        }
    }
    absent.sort_by(|left, right| column_order(left, right));
    Ok(absent)
}

fn missing_required(conn: &Connection) -> Result<Vec<String>, Error> {
    let mut absent = Vec::new();
    for column in mapping::REQUIRED {
        if !column_present(conn, column)? {
            absent.push(column);
        }
    }
    absent.sort_by(|left, right| column_order(left, right));
    Ok(absent
        .into_iter()
        .map(|column| format!("{}.{}", column.table, column.name))
        .collect())
}

fn column_present(conn: &Connection, column: &Column) -> Result<bool, Error> {
    let mut found = false;
    conn.pragma(None, "table_info", column.table, |row| {
        let name: String = row.get(1)?;
        if name.eq_ignore_ascii_case(column.name) {
            found = true;
        }
        Ok(())
    })?;
    Ok(found)
}

fn column_order(left: &Column, right: &Column) -> Ordering {
    left.table
        .as_bytes()
        .cmp(right.table.as_bytes())
        .then(left.name.as_bytes().cmp(right.name.as_bytes()))
}
