use rusqlite::Connection;

/// Version stored in `meta.schema_version`. A different value is not migrated.
pub const SCHEMA_VERSION: &str = "1";

const DDL: &str = "
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE chat (
  id          INTEGER PRIMARY KEY,
  jid         TEXT NOT NULL,
  name        TEXT NOT NULL,
  kind        TEXT NOT NULL CHECK (kind IN ('direct', 'group', 'broadcast')),
  archived    INTEGER NOT NULL DEFAULT 0,
  last_msg_ts INTEGER,
  msg_count   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE person (
  jid   TEXT PRIMARY KEY,
  name  TEXT,
  phone TEXT,
  is_me INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE message (
  id         INTEGER PRIMARY KEY,
  chat_id    INTEGER NOT NULL REFERENCES chat(id) ON DELETE CASCADE,
  ts         INTEGER NOT NULL,
  sender_jid TEXT,
  outgoing   INTEGER NOT NULL,
  kind       TEXT NOT NULL,
  text       TEXT,
  media_name TEXT,
  media_size INTEGER,
  reply_to   INTEGER,
  stanza_id  TEXT,
  deleted    INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX message_chat_ts ON message(chat_id, ts, id);
CREATE INDEX message_ts ON message(ts, id);
CREATE INDEX message_sender ON message(sender_jid, ts);

CREATE VIRTUAL TABLE message_fts USING fts5(
  text,
  content='message',
  content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER message_fts_insert AFTER INSERT ON message BEGIN
  INSERT INTO message_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TRIGGER message_fts_delete AFTER DELETE ON message BEGIN
  INSERT INTO message_fts(message_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;

CREATE TRIGGER message_fts_update AFTER UPDATE OF text ON message BEGIN
  INSERT INTO message_fts(message_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO message_fts(rowid, text) VALUES (new.id, new.text);
END;
";

/// Create the index tables, FTS triggers, and the `schema_version` row.
pub(crate) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN")?;
    let created = create_in_transaction(conn);
    match created {
        Ok(()) => conn.execute_batch("COMMIT"),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

fn create_in_transaction(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(DDL)?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION],
    )?;
    Ok(())
}
