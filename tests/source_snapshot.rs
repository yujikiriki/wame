// The shared fixture exposes helpers this test does not call.
#[allow(dead_code)]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use support::fixture::{NewMessage, Options, build, insert_message, open_writer};
use tempfile::TempDir;
use wa_mcp::source::snapshot::{self, Error};

#[test]
fn source_and_wal_sha256_stay_unchanged() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(4)).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    let chat_pk = direct_chat(&writer);
    for n in 0..3 {
        insert_message(&writer, &pending_message(chat_pk, n)).expect("pending insert");
    }
    let writer_count = message_count(&writer);
    let main_only = TempDir::new().expect("main-only dir");
    let main_only_db = main_only.path().join("ChatStorage.sqlite");
    fs::copy(&fixture.chat_storage, &main_only_db).expect("copy main file");
    let main_only_count = message_count(&open_read_only(&main_only_db));
    assert!(
        main_only_count < writer_count,
        "pending rows are not only in the WAL (main {main_only_count}, writer {writer_count})"
    );
    assert!(sidecar(&fixture.chat_storage, "-wal").is_file());

    let before = file_hashes(source.path());
    let snap = snapshot::take(&fixture.chat_storage, parent.path()).expect("snapshot");
    let after = file_hashes(source.path());
    assert_eq!(before, after, "source directory bytes changed");

    assert_eq!(snap.directory().parent(), Some(parent.path()));
    assert_snapshot_name(snap.directory());
    assert_eq!(mode(snap.directory()), 0o700);
    let copied_db = snap
        .directory()
        .join(fixture.chat_storage.file_name().expect("db name"));
    assert!(copied_db.is_file());
    assert!(
        snap.directory()
            .join(sidecar_name(&fixture.chat_storage, "-wal"))
            .is_file()
    );
    for entry in fs::read_dir(snap.directory()).expect("snapshot dir") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            assert_eq!(mode(&path), 0o600, "{}", path.display());
        }
    }
    let snap_count = message_count(snap.connection());
    assert_eq!(snap_count, writer_count);
    let write = snap
        .connection()
        .execute("CREATE TABLE snapshot_write_probe(x INTEGER)", []);
    assert!(write.is_err(), "snapshot connection accepted a write");

    insert_message(&writer, &pending_message(chat_pk, 99)).expect("later insert");
    assert_eq!(message_count(snap.connection()), writer_count);
    assert!(message_count(&writer) > writer_count);

    let again = snapshot::take(&fixture.chat_storage, parent.path()).expect("second snapshot");
    assert_ne!(snap.directory(), again.directory());
    let kept = parent.path().join("keep.txt");
    fs::write(&kept, b"keep").expect("keep");
    let first_dir = snap.directory().to_path_buf();
    let second_dir = again.directory().to_path_buf();
    drop(snap);
    drop(again);
    assert!(!first_dir.exists());
    assert!(!second_dir.exists());
    assert!(snapshot_dirs(parent.path()).is_empty());
    assert_eq!(fs::read(&kept).expect("kept"), b"keep");
}

#[test]
fn missing_source_fails_without_retry_or_leftovers() {
    let parent = TempDir::new().expect("parent dir");
    let kept = parent.path().join("keep.txt");
    fs::write(&kept, b"keep").expect("keep");
    let missing = parent.path().join("missing.sqlite");
    let started = Instant::now();
    let err = match snapshot::take(&missing, parent.path()) {
        Ok(_) => panic!("missing source produced a snapshot"),
        Err(err) => err,
    };
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(1500),
        "missing source retried for {elapsed:?}"
    );
    match err {
        Error::Io(err) => assert_eq!(err.kind(), std::io::ErrorKind::NotFound),
        other => panic!("expected a missing-file error, got {other}"),
    }
    assert!(snapshot_dirs(parent.path()).is_empty());
    assert_eq!(fs::read(&kept).expect("kept"), b"keep");
}

#[test]
fn corrupt_copy_is_rejected_after_three_attempts() {
    let parent = TempDir::new().expect("parent dir");
    let kept = parent.path().join("keep.txt");
    fs::write(&kept, b"keep").expect("keep");
    let db = parent.path().join("broken.sqlite");
    write_corrupt_database(&db);
    let opened = open_read_only(&db);
    let checked = pragma_quick_check(&opened);
    assert!(
        checked != Ok(vec!["ok".to_string()]),
        "oracle database passed quick_check: {checked:?}"
    );
    drop(opened);

    let started = Instant::now();
    let err = match snapshot::take(&db, parent.path()) {
        Ok(_) => panic!("corrupt database produced a snapshot"),
        Err(err) => err,
    };
    let elapsed = started.elapsed();
    assert!(
        matches!(err, Error::Inconsistent { .. }),
        "expected snapshot inconsistent, got {err}"
    );
    let text = err.to_string();
    assert!(
        text.contains("snapshot inconsistent"),
        "error text {text:?}"
    );
    assert!(
        elapsed >= Duration::from_secs(4),
        "expected 3 attempts 2s apart, took {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(12),
        "retries ran too long: {elapsed:?}"
    );
    assert!(snapshot_dirs(parent.path()).is_empty());
    assert_eq!(fs::read(&kept).expect("kept"), b"keep");
}

#[test]
fn later_attempt_accepts_a_repaired_database() {
    let parent = TempDir::new().expect("parent dir");
    let db = parent.path().join("flaky.sqlite");
    fs::write(&db, b"not a database").expect("garbage");
    let repaired = db.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        replace_with_valid(&repaired);
    });
    let snap = snapshot::take(&db, parent.path()).expect("repaired snapshot");
    let value: i64 = snap
        .connection()
        .query_row("SELECT v FROM marker", [], |row| row.get(0))
        .expect("marker");
    assert_eq!(value, 7);
    assert_eq!(snapshot_dirs(parent.path()).len(), 1);
    let dir = snap.directory().to_path_buf();
    drop(snap);
    assert!(!dir.exists());
}

#[test]
fn snapshot_works_without_wal_or_shm() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(5)).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    writer
        .pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .expect("checkpoint");
    let expected = message_count(&writer);
    drop(writer);
    let wal = sidecar(&fixture.chat_storage, "-wal");
    let shm = sidecar(&fixture.chat_storage, "-shm");
    if wal.exists() {
        fs::remove_file(&wal).expect("remove wal");
    }
    if shm.exists() {
        fs::remove_file(&shm).expect("remove shm");
    }
    let before = file_hashes(source.path());
    let snap = snapshot::take(&fixture.chat_storage, parent.path()).expect("snapshot");
    assert_eq!(file_hashes(source.path()), before);
    assert_eq!(message_count(snap.connection()), expected);
    assert!(!wal.exists(), "source WAL was recreated");
    assert!(!shm.exists(), "source SHM was recreated");
}

#[test]
fn concurrent_writer_never_passes_an_inconsistent_snapshot() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(4)).expect("fixture");
    let mut writer = open_writer(&fixture).expect("writer");
    let chat_pk = direct_chat(&writer);
    writer
        .execute(
            "CREATE TABLE inv (gen INTEGER PRIMARY KEY, marker INTEGER NOT NULL)",
            [],
        )
        .expect("inv");
    writer
        .execute("CREATE TABLE inv_tail (gen INTEGER PRIMARY KEY)", [])
        .expect("inv_tail");

    let stop = AtomicBool::new(false);
    let commits = AtomicU64::new(0);
    let (done_tx, done_rx) = mpsc::channel();
    thread::scope(|scope| {
        // An assertion failure unwinds this closure before `thread::scope` joins
        // the writer. The guard sets `stop` during that unwind so the writer exits.
        let _stop_on_exit = StopOnDrop(&stop);
        scope.spawn(|| {
            let result = write_generations(&mut writer, chat_pk, &stop, &commits);
            let _ = done_tx.send(result);
        });

        let started = Instant::now();
        while commits.load(Ordering::SeqCst) < 1 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "writer never committed"
            );
            thread::sleep(Duration::from_millis(5));
        }

        let mut accepted = 0;
        for _ in 0..6 {
            match snapshot::take(&fixture.chat_storage, parent.path()) {
                Ok(snap) => {
                    assert_generation_invariant(snap.connection());
                    accepted += 1;
                    let dir = snap.directory().to_path_buf();
                    drop(snap);
                    assert!(!dir.exists());
                }
                Err(Error::Inconsistent { .. }) => {}
                Err(err) => panic!("unexpected snapshot error: {err}"),
            }
        }
        assert!(
            accepted >= 1,
            "every snapshot was inconsistent; the check was never observed"
        );
        stop.store(true, Ordering::SeqCst);
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("writer finished")
            .expect("writer");
    });
    assert!(snapshot_dirs(parent.path()).is_empty());
}

#[test]
fn unreadable_source_directory_is_permission_denied() {
    let root = TempDir::new().expect("root");
    let source_dir = root.path().join("container");
    fs::create_dir(&source_dir).expect("source dir");
    let db = source_dir.join("ChatStorage.sqlite");
    fs::write(&db, b"sqlite").expect("placeholder");
    let _restore = RestoreMode {
        path: source_dir.clone(),
        mode: 0o700,
    };
    set_mode_bits(&source_dir, 0o000);
    let parent = TempDir::new().expect("parent");
    let started = Instant::now();
    let result = snapshot::take(&db, parent.path());
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "unreadable source was retried for {:?}",
        started.elapsed()
    );
    match result {
        Err(Error::Io(err)) => assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied),
        Ok(_) => panic!("unreadable source produced a snapshot"),
        Err(err) => panic!("expected permission denied, got {err}"),
    }
}

#[test]
fn source_path_that_is_a_directory_is_invalid_input() {
    let root = TempDir::new().expect("root");
    let source_dir = root.path().join("ChatStorage.sqlite");
    fs::create_dir(&source_dir).expect("directory");
    let parent = TempDir::new().expect("parent");
    let started = Instant::now();
    let result = snapshot::take(&source_dir, parent.path());
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "non-file source was retried for {:?}",
        started.elapsed()
    );
    match result {
        Err(Error::Io(err)) => assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput),
        Ok(_) => panic!("a directory was snapshotted"),
        Err(err) => panic!("expected invalid input, got {err}"),
    }
    assert!(snapshot_dirs(parent.path()).is_empty());
}

#[test]
fn contacts_database_is_copied_with_its_wal() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(2)).expect("fixture");
    let contacts = Connection::open(&fixture.contacts).expect("contacts writer");
    contacts
        .pragma_update(None, "journal_mode", "WAL")
        .expect("wal");
    contacts
        .execute("CREATE TABLE probe(n INTEGER)", [])
        .expect("probe");
    contacts
        .execute("INSERT INTO probe(n) VALUES (1)", [])
        .expect("insert");
    let wal = sidecar(&fixture.contacts, "-wal");
    let shm = sidecar(&fixture.contacts, "-shm");
    assert!(wal.is_file(), "contacts WAL missing");
    assert!(shm.is_file(), "contacts SHM missing");

    let before = file_hashes(source.path());
    let snap = snapshot::take(&fixture.chat_storage, parent.path()).expect("snapshot");
    assert_eq!(file_hashes(source.path()), before, "source bytes changed");

    let copied = snap.contacts_db().expect("contacts path");
    assert_eq!(copied, snap.directory().join("ContactsV2.sqlite").as_path());
    assert_eq!(sha256(&fixture.contacts), sha256(copied));
    assert_eq!(mode(copied), 0o600);
    let copied_wal = snap
        .directory()
        .join(sidecar_name(&fixture.contacts, "-wal"));
    let copied_shm = snap
        .directory()
        .join(sidecar_name(&fixture.contacts, "-shm"));
    assert!(copied_wal.is_file(), "contacts WAL was not copied");
    assert!(copied_shm.is_file(), "contacts SHM was not copied");
    assert_eq!(sha256(&wal), sha256(&copied_wal));
    assert_eq!(sha256(&shm), sha256(&copied_shm));
    assert_eq!(mode(&copied_wal), 0o600);
    assert_eq!(mode(&copied_shm), 0o600);
    drop(contacts);
}

#[test]
fn absent_contacts_database_is_none() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(2)).expect("fixture");
    fs::remove_file(&fixture.contacts).expect("remove contacts");
    for suffix in ["-wal", "-shm"] {
        let path = sidecar(&fixture.contacts, suffix);
        if path.exists() {
            fs::remove_file(path).expect("remove contacts sidecar");
        }
    }
    let snap = snapshot::take(&fixture.chat_storage, parent.path()).expect("snapshot");
    assert!(snap.contacts_db().is_none());
    assert!(!snap.directory().join("ContactsV2.sqlite").exists());
    assert_eq!(message_count(snap.connection()), 2);
}

#[test]
fn unreadable_contacts_database_is_an_io_error() {
    let source = TempDir::new().expect("source dir");
    let parent = TempDir::new().expect("parent dir");
    let fixture = build(source.path(), &options(1)).expect("fixture");
    let _restore = RestoreMode {
        path: fixture.contacts.clone(),
        mode: mode(&fixture.contacts),
    };
    set_mode_bits(&fixture.contacts, 0o000);
    let started = Instant::now();
    let result = snapshot::take(&fixture.chat_storage, parent.path());
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "contacts copy was retried for {:?}",
        started.elapsed()
    );
    match result {
        Err(Error::Io(err)) => assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied),
        Ok(_) => panic!("unreadable contacts database was ignored"),
        Err(err) => panic!("expected an io error, got {err}"),
    }
    assert!(snapshot_dirs(parent.path()).is_empty());
}

fn options(messages: u64) -> Options {
    Options {
        messages,
        drop_optional: Vec::new(),
        drop_required: None,
    }
}

fn pending_message(chat_pk: i64, n: i64) -> NewMessage {
    NewMessage {
        chat_pk,
        text: Some(format!("pending {n}")),
        is_from_me: true,
        cocoa_date: 721_700_000.0 + n as f64,
        from_jid: None,
        group_member: None,
        message_type: Some(0),
        stanza_id: None,
        push_name: None,
        media_item: None,
        parent_message: None,
    }
}

fn direct_chat(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT Z_PK FROM ZWACHATSESSION WHERE ZSESSIONTYPE = 0 ORDER BY Z_PK",
        [],
        |row| row.get(0),
    )
    .expect("direct chat")
}

fn message_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM ZWAMESSAGE", [], |row| row.get(0))
        .expect("message count")
}

fn open_read_only(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open read-only")
}

fn write_generations(
    conn: &mut Connection,
    chat_pk: i64,
    stop: &AtomicBool,
    commits: &AtomicU64,
) -> Result<(), String> {
    let mut generation = 0i64;
    while !stop.load(Ordering::SeqCst) {
        generation += 1;
        let tx = conn.transaction().map_err(|err| err.to_string())?;
        insert_message(&tx, &pending_message(chat_pk, generation))
            .map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT INTO inv (gen, marker) VALUES (?1, ?1)",
            [generation],
        )
        .map_err(|err| err.to_string())?;
        tx.execute("INSERT INTO inv_tail (gen) VALUES (?1)", [generation])
            .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        commits.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn assert_generation_invariant(conn: &Connection) {
    let inv = int_pairs(conn, "SELECT gen, marker FROM inv ORDER BY gen");
    let tail = ints(conn, "SELECT gen FROM inv_tail ORDER BY gen");
    assert!(
        !inv.is_empty(),
        "accepted snapshot contains no committed generation"
    );
    assert_eq!(
        inv.len(),
        tail.len(),
        "inv and inv_tail counts differ: {inv:?} vs {tail:?}"
    );
    for (index, ((generation, marker), tail_gen)) in inv.iter().zip(tail.iter()).enumerate() {
        let expected = i64::try_from(index).expect("index") + 1;
        assert_eq!(*generation, expected, "gap or reorder in inv: {inv:?}");
        assert_eq!(
            *marker, *generation,
            "partial generation {generation} marker {marker}"
        );
        assert_eq!(
            *tail_gen, *generation,
            "partial generation {generation} missing tail"
        );
    }
}

fn int_pairs(conn: &Connection, sql: &str) -> Vec<(i64, i64)> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("rows")
        .map(|row| row.expect("pair"))
        .collect()
}

fn ints(conn: &Connection, sql: &str) -> Vec<i64> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("rows")
        .map(|value| value.expect("int"))
        .collect()
}

fn pragma_quick_check(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare("PRAGMA quick_check")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row?);
    }
    Ok(messages)
}

fn write_corrupt_database(path: &Path) {
    let conn = Connection::open(path).expect("create");
    conn.execute(
        "CREATE TABLE pages(id INTEGER PRIMARY KEY, payload BLOB NOT NULL)",
        [],
    )
    .expect("table");
    for id in 0..40 {
        conn.execute(
            "INSERT INTO pages(payload) VALUES (?1)",
            [vec![u8::try_from(id).expect("id"); 3000]],
        )
        .expect("insert");
    }
    conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .expect("checkpoint");
    drop(conn);
    if sidecar(path, "-wal").exists() {
        fs::remove_file(sidecar(path, "-wal")).expect("remove wal");
    }
    if sidecar(path, "-shm").exists() {
        fs::remove_file(sidecar(path, "-shm")).expect("remove shm");
    }
    let mut bytes = fs::read(path).expect("read db");
    assert!(bytes.len() > 100, "database header is missing");
    let pages = u32::from_be_bytes(bytes[28..32].try_into().expect("page count"));
    bytes[28..32].copy_from_slice(&pages.saturating_add(10).to_be_bytes());
    fs::write(path, &bytes).expect("write corrupt db");
}

fn replace_with_valid(path: &Path) {
    let tmp = path.with_file_name("flaky-replacement.sqlite");
    if tmp.exists() {
        fs::remove_file(&tmp).expect("remove replacement");
    }
    let conn = Connection::open(&tmp).expect("valid db");
    conn.execute("CREATE TABLE marker(v INTEGER NOT NULL)", [])
        .expect("marker table");
    conn.execute("INSERT INTO marker(v) VALUES (7)", [])
        .expect("marker row");
    conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .expect("checkpoint");
    drop(conn);
    for suffix in ["-wal", "-shm"] {
        let sidecar = sidecar(&tmp, suffix);
        if sidecar.exists() {
            fs::remove_file(sidecar).expect("remove sidecar");
        }
    }
    fs::rename(&tmp, path).expect("replace source");
}

fn file_hashes(dir: &Path) -> BTreeMap<Vec<u8>, [u8; 32]> {
    let mut paths = fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    paths.sort();
    let mut hashes = BTreeMap::new();
    for path in paths {
        let name = path.file_name().expect("name").as_bytes().to_vec();
        hashes.insert(name, sha256(&path));
    }
    hashes
}

fn sha256(path: &Path) -> [u8; 32] {
    let data = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let digest = Sha256::digest(&data);
    let bytes = digest.as_slice();
    let mut out = [0u8; 32];
    out.copy_from_slice(bytes);
    out
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    db.with_file_name(sidecar_name(db, suffix))
}

fn sidecar_name(db: &Path, suffix: &str) -> std::ffi::OsString {
    let mut name = db.file_name().expect("file name").to_os_string();
    name.push(suffix);
    name
}

fn snapshot_dirs(parent: &Path) -> Vec<PathBuf> {
    let mut dirs = fs::read_dir(parent)
        .expect("read parent")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("snapshot-"))
        })
        .collect::<Vec<_>>();
    dirs.sort();
    dirs
}

fn assert_snapshot_name(dir: &Path) {
    let name = dir.file_name().expect("name").to_str().expect("utf-8 name");
    let prefix = format!("snapshot-{}-", std::process::id());
    assert!(name.starts_with(&prefix), "{name}");
    let stamp = &name[prefix.len()..];
    assert!(
        !stamp.is_empty() && stamp.bytes().all(|byte| byte.is_ascii_digit()),
        "{name}"
    );
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

fn set_mode_bits(path: &Path, bits: u32) {
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(bits);
    fs::set_permissions(path, permissions)
        .unwrap_or_else(|err| panic!("chmod {bits:o} {}: {err}", path.display()));
}

/// Restores a mode when dropped, before a surrounding [`TempDir`] is removed.
struct RestoreMode {
    path: PathBuf,
    mode: u32,
}

impl Drop for RestoreMode {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::metadata(&self.path) {
            let mut permissions = metadata.permissions();
            permissions.set_mode(self.mode);
            let _ = fs::set_permissions(&self.path, permissions);
        }
    }
}

struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
