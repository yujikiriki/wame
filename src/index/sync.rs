//! Full rebuild of the derived index.
//!
//! [`stage`] holds `index.lock` and writes a complete `index.db.new`.
//! [`Staged::publish`] renames that file over `index.db`. Dropping a staged
//! rebuild without publishing deletes `index.db.new` and leaves `index.db`
//! in place.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::open_writer;
use super::rows::{Scope, ScopeMode, SourceChat, SourceMessage, SourcePerson, SyncBatch};

/// One full rebuild into `dir` (`index.db` and `index.lock` live there).
pub struct Full<'a> {
    pub dir: &'a Path,
    pub batch: &'a SyncBatch,
    pub scope: &'a Scope,
    /// Stored in `meta.source_path` when set.
    pub source_path: Option<&'a str>,
    /// Stored in `meta.last_sync_unix`.
    pub now_unix: i64,
}

/// `index.db.new` is complete and `index.lock` is still held.
///
/// The previous `index.db` is unchanged until [`Staged::publish`].
#[must_use = "dropping a staged rebuild leaves the previous index in place"]
pub struct Staged {
    lock: File,
    dir: PathBuf,
    new_path: PathBuf,
}

/// Full rebuild failed. [`Error::Busy`] is the only refusal of a second sync.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    /// `index.lock` is already held.
    Busy,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Busy => write!(f, "another sync is running"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Sqlite(err) => Some(err),
            Self::Busy => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Unpublished `index.db.new` holds message text. A publish error drops
        // `self` too, so the same removal covers that path. `index.db` is not
        // renamed here. Closing `lock` releases `index.lock`.
        let _ = remove_db(&self.new_path);
        let _ = &self.lock;
    }
}

impl Staged {
    /// Replaces `index.db` with the staged file and releases `index.lock`.
    pub fn publish(self) -> Result<(), Error> {
        let dest = self.dir.join("index.db");
        let new_path = self.new_path.clone();
        let published = (|| -> Result<(), Error> {
            discard_sidecars(&dest)?;
            fs::rename(&new_path, &dest)?;
            set_owner_mode(&dest)?;
            Ok(())
        })();
        if published.is_err() {
            let _ = remove_db(&new_path);
        }
        published
    }
}

/// Rebuilds the index and publishes it.
pub fn full(job: &Full<'_>) -> Result<(), Error> {
    stage(job)?.publish()
}

/// Writes `index.db.new` under `index.lock` and does not rename it.
pub fn stage(job: &Full<'_>) -> Result<Staged, Error> {
    let lock = lock_exclusive(&job.dir.join("index.lock"))?;
    let new_path = job.dir.join("index.db.new");
    if let Err(err) = write_new(job, &new_path) {
        let _ = remove_db(&new_path);
        drop(lock);
        return Err(err);
    }
    Ok(Staged {
        lock,
        dir: job.dir.to_path_buf(),
        new_path,
    })
}

struct BuiltChat {
    pk: i64,
    jid: String,
    name: String,
    kind: String,
    archived: bool,
}

struct PersonRow {
    jid: String,
    name: Option<String>,
    phone: Option<String>,
    is_me: bool,
}

struct Built<'a> {
    chats: Vec<BuiltChat>,
    messages: Vec<&'a SourceMessage>,
    people: Vec<PersonRow>,
    warnings: Vec<String>,
    high_water: i64,
}

const PREVIOUS_UNREADABLE: &str =
    "previous index unreadable; text of deleted messages was not carried over";

fn write_new(job: &Full<'_>, new_path: &Path) -> Result<(), Error> {
    remove_db(new_path)?;
    let old = job.dir.join("index.db");
    let previous = classify_previous(&old);
    let conn = open_writer(new_path).map_err(open_error)?;
    let mut built = build(job);
    if previous == Previous::Unreadable {
        built.warnings.push(PREVIOUS_UNREADABLE.to_string());
    }
    write_rows(&conn, job, &built)?;
    if previous == Previous::Ready && carry_over(&conn, &old).is_err() {
        append_warning(&conn, PREVIOUS_UNREADABLE)?;
    }
    checkpoint(&conn)?;
    drop(conn);
    discard_sidecars(new_path)?;
    if old.is_file() {
        let _ = fold_wal(&old);
    }
    let _ = discard_sidecars(&old);
    Ok(())
}

fn open_error(err: super::OpenError) -> Error {
    Error::Io(io::Error::other(err))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Previous {
    Absent,
    Ready,
    Unreadable,
}

fn classify_previous(path: &Path) -> Previous {
    match fs::metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Previous::Absent,
        Err(_) => Previous::Unreadable,
        Ok(meta) if !meta.is_file() => Previous::Unreadable,
        Ok(_) => match carry_columns_present(path) {
            Ok(true) => Previous::Ready,
            _ => Previous::Unreadable,
        },
    }
}

fn carry_columns_present(path: &Path) -> Result<bool, Error> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let table = match conn.query_row(
        "SELECT name FROM sqlite_master \
         WHERE type = 'table' AND name = 'message' COLLATE NOCASE",
        [],
        |row| row.get::<_, String>(0),
    ) {
        Ok(name) => name,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    let pragma = format!("PRAGMA table_info({})", quote_ident(&table));
    let mut stmt = conn.prepare(&pragma)?;
    let mut rows = stmt.query([])?;
    let mut names = Vec::new();
    while let Some(row) = rows.next()? {
        names.push(row.get::<_, String>(1)?);
    }
    Ok(["id", "text", "kind", "deleted"]
        .iter()
        .all(|need| names.iter().any(|name| name.eq_ignore_ascii_case(need))))
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn append_warning(conn: &Connection, warning: &str) -> Result<(), Error> {
    let current: String =
        conn.query_row("SELECT value FROM meta WHERE key = 'warnings'", [], |row| {
            row.get(0)
        })?;
    let mut warnings: Vec<String> = serde_json::from_str(&current)
        .map_err(|err| Error::Io(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    warnings.push(warning.to_string());
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'warnings'",
        [json_strings(&warnings)?],
    )?;
    Ok(())
}

#[derive(serde::Serialize)]
struct ScopeFingerprint {
    mode: &'static str,
    exclude_chats: Vec<String>,
    exclude_contacts: Vec<String>,
    allow_chats: Vec<String>,
}

fn scope_json(scope: &Scope) -> Result<String, Error> {
    let fingerprint = ScopeFingerprint {
        mode: match scope.mode {
            ScopeMode::All => "all",
            ScopeMode::Allowlist => "allowlist",
        },
        exclude_chats: sorted_copy(&scope.exclude_chats),
        exclude_contacts: sorted_copy(&scope.exclude_contacts),
        allow_chats: sorted_copy(&scope.allow_chats),
    };
    serde_json::to_string(&fingerprint)
        .map_err(|err| Error::Io(io::Error::new(io::ErrorKind::InvalidData, err)))
}

fn sorted_copy(values: &[String]) -> Vec<String> {
    let mut copied = values.to_vec();
    copied.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    copied
}

fn build<'a>(job: &'a Full<'a>) -> Built<'a> {
    let by_jid = person_index(job.batch);
    let named: Vec<BuiltChat> = job
        .batch
        .chats
        .iter()
        .map(|chat| BuiltChat {
            pk: chat.pk,
            jid: chat.jid.clone(),
            name: chat_name(chat, &by_jid),
            kind: chat.kind.clone(),
            archived: chat.archived,
        })
        .collect();

    let mut warnings = job.batch.warnings.clone();
    for entry in job
        .scope
        .exclude_chats
        .iter()
        .chain(job.scope.allow_chats.iter())
    {
        if !named
            .iter()
            .any(|chat| chat.jid == *entry || same_name(&chat.name, entry))
        {
            warnings.push(format!("unknown scope name: {entry}"));
        }
    }

    let chats: Vec<BuiltChat> = named
        .into_iter()
        .filter(|chat| in_scope(chat, job.scope))
        .collect();
    let kept: BTreeSet<i64> = chats.iter().map(|chat| chat.pk).collect();
    let messages: Vec<&SourceMessage> = job
        .batch
        .messages
        .iter()
        .filter(|message| kept.contains(&message.chat_pk))
        .collect();

    let mut jids = BTreeSet::new();
    if let Some(own) = job.batch.own_jid.as_deref() {
        jids.insert(own.to_string());
    }
    for chat in &chats {
        if chat.kind == "direct" {
            jids.insert(chat.jid.clone());
        }
    }
    for message in &messages {
        if message.outgoing {
            continue;
        }
        if let Some(sender) = message.sender_jid.as_deref() {
            jids.insert(sender.to_string());
        }
    }
    let people = jids
        .into_iter()
        .map(|jid| {
            let partner = direct_partner(job.batch, &jid, &kept);
            let name = person_name(&jid, partner, &by_jid);
            let phone = phone_number(&jid);
            let is_me = job.batch.own_jid.as_deref() == Some(jid.as_str());
            PersonRow {
                jid,
                name,
                phone,
                is_me,
            }
        })
        .collect();

    Built {
        chats,
        messages,
        people,
        warnings,
        high_water: high_water(job.batch),
    }
}

fn person_index(batch: &SyncBatch) -> BTreeMap<&str, &SourcePerson> {
    let mut people = BTreeMap::new();
    for person in &batch.people {
        people.insert(person.jid.as_str(), person);
    }
    people
}

fn in_scope(chat: &BuiltChat, scope: &Scope) -> bool {
    if matches_any(chat, &scope.exclude_chats) {
        return false;
    }
    if chat.kind == "direct" && scope.exclude_contacts.iter().any(|jid| jid == &chat.jid) {
        return false;
    }
    match scope.mode {
        ScopeMode::All => true,
        ScopeMode::Allowlist => matches_any(chat, &scope.allow_chats),
    }
}

fn matches_any(chat: &BuiltChat, entries: &[String]) -> bool {
    entries
        .iter()
        .any(|entry| entry == &chat.jid || same_name(entry, &chat.name))
}

fn same_name(left: &str, right: &str) -> bool {
    left.chars()
        .flat_map(char::to_lowercase)
        .eq(right.chars().flat_map(char::to_lowercase))
}

fn chat_name(chat: &SourceChat, people: &BTreeMap<&str, &SourcePerson>) -> String {
    if chat.kind == "direct" {
        person_name(&chat.jid, chat.partner_name.as_deref(), people)
            .unwrap_or_else(|| chat.jid.clone())
    } else {
        match chat.partner_name.as_deref() {
            Some(name) if !name.is_empty() => name.to_string(),
            Some(_) => String::new(),
            None => chat.jid.clone(),
        }
    }
}

fn person_name(
    jid: &str,
    partner: Option<&str>,
    people: &BTreeMap<&str, &SourcePerson>,
) -> Option<String> {
    let source = people.get(jid).copied();
    let address = source.and_then(|person| person.address_book_name.as_deref());
    let push = source.and_then(|person| person.push_name.as_deref());
    let phone = phone_number(jid);
    first_present([address, partner, push, phone.as_deref()])
}

fn direct_partner<'a>(batch: &'a SyncBatch, jid: &str, kept: &BTreeSet<i64>) -> Option<&'a str> {
    batch.chats.iter().find_map(|chat| {
        if kept.contains(&chat.pk) && chat.kind == "direct" && chat.jid == jid {
            chat.partner_name.as_deref().filter(|name| !name.is_empty())
        } else {
            None
        }
    })
}

fn first_present(candidates: [Option<&str>; 4]) -> Option<String> {
    candidates.into_iter().find_map(|candidate| {
        candidate
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn phone_number(jid: &str) -> Option<String> {
    let (local, domain) = jid.split_once('@')?;
    if domain == "s.whatsapp.net"
        && !local.is_empty()
        && local.bytes().all(|byte| byte.is_ascii_digit())
    {
        Some(local.to_string())
    } else {
        None
    }
}

fn high_water(batch: &SyncBatch) -> i64 {
    let mut max = None;
    for message in &batch.messages {
        max = Some(max.map_or(message.pk, |seen: i64| seen.max(message.pk)));
    }
    for pk in &batch.source_pks_in_window {
        max = Some(max.map_or(*pk, |seen: i64| seen.max(*pk)));
    }
    max.unwrap_or(0)
}

fn write_rows(conn: &Connection, job: &Full<'_>, built: &Built<'_>) -> Result<(), Error> {
    conn.execute_batch("BEGIN")?;
    let inserted = insert_all(conn, job, built);
    match inserted {
        Ok(()) => conn.execute_batch("COMMIT").map_err(Error::from),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

fn insert_all(conn: &Connection, job: &Full<'_>, built: &Built<'_>) -> Result<(), Error> {
    let stats = message_stats(&built.messages);
    let mut insert_chat = conn.prepare(
        "INSERT INTO chat (id, jid, name, kind, archived, last_msg_ts, msg_count) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for chat in &built.chats {
        let (count, last) = stats.get(&chat.pk).copied().unwrap_or((0, None));
        insert_chat.execute((
            chat.pk,
            chat.jid.as_str(),
            chat.name.as_str(),
            chat.kind.as_str(),
            i64::from(chat.archived),
            last,
            count,
        ))?;
    }
    drop(insert_chat);

    let mut insert_person =
        conn.prepare("INSERT INTO person (jid, name, phone, is_me) VALUES (?1, ?2, ?3, ?4)")?;
    for person in &built.people {
        insert_person.execute((
            person.jid.as_str(),
            person.name.as_deref(),
            person.phone.as_deref(),
            i64::from(person.is_me),
        ))?;
    }
    drop(insert_person);

    let mut insert_message = conn.prepare(
        "INSERT INTO message ( \
            id, chat_id, ts, sender_jid, outgoing, kind, text, \
            media_name, media_size, reply_to, stanza_id, deleted \
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?;
    for message in &built.messages {
        let sender = if message.outgoing {
            None
        } else {
            message.sender_jid.as_deref()
        };
        insert_message.execute((
            message.pk,
            message.chat_pk,
            message.ts,
            sender,
            i64::from(message.outgoing),
            message.kind.as_str(),
            message.text.as_deref(),
            message.media_name.as_deref(),
            message.media_size,
            message.reply_to_pk,
            message.stanza_id.as_deref(),
            i64::from(message.source_deleted),
        ))?;
    }
    drop(insert_message);

    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('last_sync_unix', ?1)",
        [job.now_unix.to_string()],
    )?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('high_water_pk', ?1)",
        [built.high_water.to_string()],
    )?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('warnings', ?1)",
        [json_strings(&built.warnings)?],
    )?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('scope', ?1)",
        [scope_json(job.scope)?],
    )?;
    if let Some(source) = job.source_path {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('source_path', ?1)",
            [source],
        )?;
    }
    Ok(())
}

fn message_stats(messages: &[&SourceMessage]) -> BTreeMap<i64, (i64, Option<i64>)> {
    let mut stats = BTreeMap::new();
    for message in messages {
        let entry = stats.entry(message.chat_pk).or_insert((0i64, None));
        entry.0 += 1;
        entry.1 = Some(entry.1.map_or(message.ts, |seen: i64| seen.max(message.ts)));
    }
    stats
}

fn carry_over(conn: &Connection, old: &Path) -> Result<(), Error> {
    let path = utf8_path(old)?;
    conn.execute("ATTACH DATABASE ?1 AS previous", [path])?;
    let copied = copy_retained(conn);
    let detached = conn.execute("DETACH DATABASE previous", []);
    match (copied, detached) {
        (Ok(()), Ok(_)) => Ok(()),
        (Err(err), _) => Err(err),
        (Ok(()), Err(err)) => Err(err.into()),
    }
}

fn copy_retained(conn: &Connection) -> Result<(), Error> {
    conn.execute_batch("BEGIN")?;
    let updated = conn.execute(
        "UPDATE main.message
         SET text = (
               SELECT retained.text
               FROM previous.message AS retained
               WHERE retained.id = main.message.id
             ),
             kind = (
               SELECT retained.kind
               FROM previous.message AS retained
               WHERE retained.id = main.message.id
             )
         WHERE main.message.deleted = 1
           AND main.message.text IS NULL
           AND EXISTS (
             SELECT 1
             FROM previous.message AS retained
             WHERE retained.id = main.message.id
               AND retained.text IS NOT NULL
           )",
        [],
    );
    match updated {
        Ok(_) => conn.execute_batch("COMMIT").map_err(Error::from),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err.into())
        }
    }
}

fn checkpoint(conn: &Connection) -> Result<(), Error> {
    let _: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    Ok(())
}

fn fold_wal(path: &Path) -> Result<(), Error> {
    let conn = Connection::open(path)?;
    checkpoint(&conn)?;
    drop(conn);
    discard_sidecars(path)
}

fn json_strings(values: &[String]) -> Result<String, Error> {
    serde_json::to_string(values)
        .map_err(|err| Error::Io(io::Error::new(io::ErrorKind::InvalidData, err)))
}

fn utf8_path(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "database path is not utf-8",
        ))
    })
}

fn lock_exclusive(path: &Path) -> Result<File, Error> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    set_owner_mode(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Busy),
        Err(TryLockError::Error(err)) => Err(Error::Io(err)),
    }
}

fn set_owner_mode(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn remove_db(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    discard_sidecars(path)
}

fn discard_sidecars(path: &Path) -> Result<(), Error> {
    for suffix in ["-wal", "-shm"] {
        match fs::remove_file(with_suffix(path, suffix)) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}
