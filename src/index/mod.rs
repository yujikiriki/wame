pub mod chatref;
pub mod fts_query;
pub mod query;
pub mod rows;
pub mod schema;
pub mod sync;
pub mod time;

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

/// Failure opening the derived index.
#[derive(Debug)]
pub enum OpenError {
    /// `meta.schema_version` is present and is not this binary's version.
    SchemaVersion {
        found: String,
        expected: &'static str,
    },
    /// The file has no `schema_version` row (missing table or missing key).
    SchemaMissing,
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaVersion { found, expected } => write!(
                f,
                "index schema version {found} does not match {expected}; run `wa-mcp sync --full`"
            ),
            Self::SchemaMissing => {
                write!(f, "index has no schema_version; run `wa-mcp sync --full`")
            }
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Io(err) => Some(err),
            Self::SchemaVersion { .. } | Self::SchemaMissing => None,
        }
    }
}

impl From<rusqlite::Error> for OpenError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<std::io::Error> for OpenError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Open an existing index for reading. Does not create the database file.
///
/// Does not run `PRAGMA journal_mode`. That pragma writes. [`open_writer`]
/// and sync already persist `journal_mode=WAL`, so a later `PRAGMA
/// journal_mode` on this connection still reports `wal`. This connection
/// sets the per-connection pragmas `synchronous=NORMAL` and
/// `foreign_keys=ON`, then checks `schema_version`.
///
/// SQLite creates `-wal` and `-shm` while opening a WAL database whose
/// sidecars were absent (sync checkpoints and removes them). Those files
/// are restricted to owner read/write (`0600`), the same mode as the
/// database file. The database bytes are left unchanged.
pub fn open_read_only(path: &Path) -> Result<Connection, OpenError> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    restrict_owner_read_write(path)?;
    apply_read_pragmas(&conn)?;
    check_schema_version(&conn)?;
    Ok(conn)
}

/// Open an index for writing, creating the schema when the file has no tables.
pub fn open_writer(path: &Path) -> Result<Connection, OpenError> {
    create_empty_owner_file(path)?;
    let conn = Connection::open(path)?;
    apply_pragmas(&conn)?;
    if user_table_count(&conn)? == 0 {
        schema::create(&conn)?;
    }
    check_schema_version(&conn)?;
    restrict_owner_read_write(path)?;
    Ok(conn)
}

fn apply_pragmas(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    apply_read_pragmas(conn)
}

fn apply_read_pragmas(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

fn check_schema_version(conn: &Connection) -> Result<(), OpenError> {
    let has_meta: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
        [],
        |row| row.get(0),
    )?;
    if has_meta == 0 {
        return Err(OpenError::SchemaMissing);
    }
    let found: String = match conn.query_row(
        "SELECT value FROM meta WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    ) {
        Ok(value) => value,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Err(OpenError::SchemaMissing),
        Err(err) => return Err(err.into()),
    };
    if found != schema::SCHEMA_VERSION {
        return Err(OpenError::SchemaVersion {
            found,
            expected: schema::SCHEMA_VERSION,
        });
    }
    Ok(())
}

fn user_table_count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master \
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        [],
        |row| row.get(0),
    )
}

fn create_empty_owner_file(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?;
    Ok(())
}

fn restrict_owner_read_write(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for suffix in ["", "-wal", "-shm"] {
            let file = sidecar(path, suffix);
            if suffix.is_empty() || file.exists() {
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ErrorCode;
    use std::path::PathBuf;

    fn temp_index() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.db");
        (dir, path)
    }

    fn insert_chat(conn: &Connection, id: i64, kind: &str) {
        conn.execute(
            "INSERT INTO chat (id, jid, name, kind) VALUES (?1, ?2, ?3, ?4)",
            (
                id,
                format!("{id}@s.whatsapp.net"),
                format!("Chat {id}"),
                kind,
            ),
        )
        .unwrap();
    }

    fn fts_rowids(conn: &Connection, term: &str) -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT rowid FROM message_fts WHERE message_fts MATCH ?1")
            .unwrap();
        let mut rows = stmt.query([term]).unwrap();
        let mut ids = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            ids.push(row.get::<_, i64>(0).unwrap());
        }
        ids.sort();
        ids
    }

    fn constraint(result: rusqlite::Result<usize>) {
        let err = result.unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(ErrorCode::ConstraintViolation),
            "{err}"
        );
    }

    fn index_sql(conn: &Connection, name: &str) -> String {
        conn.query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn schema_creates_tables_indexes_and_version() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();
        let mut names = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT name FROM sqlite_master WHERE name IN \
                     ('meta', 'chat', 'person', 'message', 'message_fts')",
                )
                .unwrap();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                names.push(row.get::<_, String>(0).unwrap());
            }
        }
        names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        assert_eq!(names, ["chat", "message", "message_fts", "meta", "person",]);

        assert!(index_sql(&conn, "message_chat_ts").ends_with("message(chat_id, ts, id)"));
        assert!(index_sql(&conn, "message_ts").ends_with("message(ts, id)"));
        assert!(index_sql(&conn, "message_sender").ends_with("message(sender_jid, ts)"));

        let fts_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'message_fts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            fts_sql.contains("unicode61 remove_diacritics 2"),
            "{fts_sql}"
        );

        let version: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);

        drop(conn);
        let conn = open_writer(&path).unwrap();
        let version: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }

    #[test]
    fn schema_enforces_named_constraints() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();

        insert_chat(&conn, 1, "direct");
        insert_chat(&conn, 2, "group");
        insert_chat(&conn, 3, "broadcast");
        constraint(conn.execute(
            "INSERT INTO chat (id, jid, name, kind) VALUES (9, 'x@s.whatsapp.net', 'X', 'status')",
            [],
        ));
        constraint(conn.execute(
            "INSERT INTO chat (id, jid, kind) VALUES (10, 'x@s.whatsapp.net', 'direct')",
            [],
        ));

        let (archived, last_msg_ts, msg_count): (i64, Option<i64>, i64) = conn
            .query_row(
                "SELECT archived, last_msg_ts, msg_count FROM chat WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(archived, 0);
        assert_eq!(last_msg_ts, None);
        assert_eq!(msg_count, 0);

        conn.execute("INSERT INTO person (jid) VALUES ('me@s.whatsapp.net')", [])
            .unwrap();
        let is_me: i64 = conn
            .query_row(
                "SELECT is_me FROM person WHERE jid = 'me@s.whatsapp.net'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(is_me, 0);
        constraint(conn.execute(
            "INSERT INTO person (jid, is_me) VALUES ('other@s.whatsapp.net', NULL)",
            [],
        ));

        conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
             VALUES (1, 1, 100, 0, 'text', NULL)",
            [],
        )
        .unwrap();
        let (text, deleted): (Option<String>, i64) = conn
            .query_row(
                "SELECT text, deleted FROM message WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(text, None);
        assert_eq!(deleted, 0);
        constraint(conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, text) \
             VALUES (2, 1, 101, 1, 'no kind')",
            [],
        ));
        conn.execute(
            "INSERT INTO message (
                id, chat_id, ts, sender_jid, outgoing, kind, text,
                media_name, media_size, reply_to, stanza_id, deleted
             ) VALUES (3, 1, 200, 'a@s.whatsapp.net', 0, 'image', 'caption', \
             'pic.jpg', 12, 1, 'stanza', 0)",
            [],
        )
        .unwrap();

        constraint(conn.execute(
            "INSERT INTO meta (key, value) VALUES ('schema_version', 'again')",
            [],
        ));
        constraint(conn.execute("INSERT INTO meta (key, value) VALUES ('empty', NULL)", []));

        conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
             VALUES (20, 2, 300, 0, 'text', 'beta stays')",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM chat WHERE id = 1", []).unwrap();
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message WHERE chat_id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(fts_rowids(&conn, "caption"), Vec::<i64>::new());
        assert_eq!(fts_rowids(&conn, "beta"), vec![20]);
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM message WHERE id = 20", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[test]
    fn fts_triggers_keep_message_fts_in_step() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();
        insert_chat(&conn, 1, "direct");
        conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
             VALUES (7, 1, 1, 0, 'text', 'hello world')",
            [],
        )
        .unwrap();
        assert_eq!(fts_rowids(&conn, "hello"), vec![7]);
        assert_eq!(fts_rowids(&conn, "world"), vec![7]);

        conn.execute("UPDATE message SET text = 'goodbye' WHERE id = 7", [])
            .unwrap();
        assert_eq!(fts_rowids(&conn, "hello"), Vec::<i64>::new());
        assert_eq!(fts_rowids(&conn, "goodbye"), vec![7]);

        conn.execute("UPDATE message SET deleted = 1 WHERE id = 7", [])
            .unwrap();
        assert_eq!(fts_rowids(&conn, "goodbye"), vec![7]);

        conn.execute("DELETE FROM message WHERE id = 7", [])
            .unwrap();
        assert_eq!(fts_rowids(&conn, "goodbye"), Vec::<i64>::new());
    }

    #[test]
    fn fts_match_is_accent_insensitive() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();
        insert_chat(&conn, 1, "group");
        conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
             VALUES (4, 1, 1, 0, 'text', 'La reunión es mañana')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, chat_id, ts, outgoing, kind, text) \
             VALUES (5, 1, 2, 1, 'text', 'unrelated picnic')",
            [],
        )
        .unwrap();
        assert_eq!(fts_rowids(&conn, "reunion"), vec![4]);
        assert_eq!(fts_rowids(&conn, "reunión"), vec![4]);
        assert_eq!(fts_rowids(&conn, "manana"), vec![4]);
        assert_eq!(fts_rowids(&conn, "picnic"), vec![5]);
    }

    #[test]
    fn read_only_open_rejects_writes() {
        let (_dir, path) = temp_index();
        let missing = open_read_only(&path).unwrap_err();
        assert!(
            matches!(
                missing,
                OpenError::Sqlite(ref err)
                    if err.sqlite_error_code() == Some(ErrorCode::CannotOpen)
            ),
            "{missing:?}"
        );
        assert!(!path.exists());

        open_writer(&path).unwrap();
        let conn = open_read_only(&path).unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);
        let err = conn
            .execute("INSERT INTO meta (key, value) VALUES ('probe', '1')", [])
            .unwrap_err();
        assert_eq!(err.sqlite_error_code(), Some(ErrorCode::ReadOnly), "{err}");
    }

    #[test]
    fn mismatched_schema_version_is_rejected() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();
        conn.execute(
            "UPDATE meta SET value = '999' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
        drop(conn);

        let err = open_read_only(&path).unwrap_err();
        match &err {
            OpenError::SchemaVersion { found, expected } => {
                assert_eq!(found, "999");
                assert_eq!(*expected, schema::SCHEMA_VERSION);
            }
            other => panic!("expected schema version mismatch, got {other:?}"),
        }
        assert!(
            err.to_string().contains("run `wa-mcp sync --full`"),
            "{err}"
        );

        let err = open_writer(&path).unwrap_err();
        assert!(matches!(err, OpenError::SchemaVersion { .. }), "{err:?}");
        assert!(
            err.to_string().contains("run `wa-mcp sync --full`"),
            "{err}"
        );

        let raw = Connection::open(&path).unwrap();
        let value: String = raw
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, "999");
    }

    #[test]
    fn writer_sets_pragmas_and_owner_only_files() {
        let (_dir, path) = temp_index();
        let conn = open_writer(&path).unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        let synchronous: i64 = conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1);
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for suffix in ["", "-wal", "-shm"] {
                let mut name = path.as_os_str().to_os_string();
                name.push(suffix);
                let file = PathBuf::from(name);
                let mode = std::fs::metadata(&file)
                    .unwrap_or_else(|err| panic!("missing {}: {err}", file.display()))
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600, "{}", file.display());
            }
        }
    }
}
