#[allow(dead_code)]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use support::fixture::{
    NewMessage, Options, build, delete_for_everyone, delete_for_me, edit_message, insert_message,
    open_writer,
};
use tempfile::TempDir;

const KNOWN_MESSAGE_TYPES: [i64; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 14, 15];

const FULL_DISK_ACCESS: &str = "Grant Full Disk Access to your terminal app, then run wame doctor.";
const SCHEMA_MISMATCH_FIX: &str =
    "Run wame doctor for details; WhatsApp's database layout is not a known version.";
const INCONSISTENT_COPY: &str =
    "the WhatsApp database copy is inconsistent (it was being written); try again in a minute";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Summary {
    chats: i64,
    added: i64,
    updated: i64,
    removed: i64,
    duration_ms: u128,
    warnings: Vec<String>,
}

struct HeldSource {
    _root: TempDir,
    database: PathBuf,
    preferences: PathBuf,
    _writer: Connection,
}

struct RestoreMode<'a> {
    path: &'a Path,
    mode: u32,
}

impl Drop for RestoreMode<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.path, fs::Permissions::from_mode(self.mode));
    }
}

#[test]
fn full_sync_indexes_fixture_and_leaves_source_bytes_unchanged() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    install_preferences(home.path(), &source.preferences);
    point_source_at(home.path(), &source.database, None);
    let before = source_hashes(&source.database);
    let started = unix_seconds(SystemTime::now());

    let ran = run_sync(home.path(), &["sync", "--full"]);

    let finished = unix_seconds(SystemTime::now());
    assert_eq!(
        ran.code, 0,
        "stderr:\n{}\nstdout:\n{}",
        ran.stderr, ran.stdout
    );
    assert!(ran.stderr.is_empty(), "stderr:\n{}", ran.stderr);
    assert_eq!(source_hashes(&source.database), before);
    assert!(
        snapshot_names(home.path()).is_empty(),
        "snapshot left behind"
    );

    let summary = parse_summary(&ran.stdout);
    assert!(
        summary.duration_ms < 120_000,
        "duration {}",
        summary.duration_ms
    );
    let index = index_db(home.path());
    let expected_chats = source_chat_ids(&source.database);
    let expected_messages = source_message_ids(&source.database, &expected_chats);
    assert!(!expected_messages.is_empty());
    assert_eq!(summary.chats, i64::try_from(expected_chats.len()).unwrap());
    assert_eq!(chat_ids(&index), expected_chats);
    assert_eq!(message_ids(&index), expected_messages);
    assert_eq!(
        summary.added,
        i64::try_from(expected_messages.len()).unwrap()
    );
    assert_eq!(summary.updated, 0);
    assert_eq!(summary.removed, 0);

    let own = own_jid_from_plist(&preferences_path(home.path()));
    assert_eq!(me_jids(&index), BTreeSet::from([own]));
    assert!(
        !summary
            .warnings
            .iter()
            .any(|warning| warning.contains("ZWAADDRESSBOOKCONTACT")),
        "address book was not decoded: {:?}",
        summary.warnings
    );
    assert!(
        !summary
            .warnings
            .iter()
            .any(|warning| warning.contains("preferences plist")),
        "plist warning leaked: {:?}",
        summary.warnings
    );
    let unknown = unknown_type_counts(&source.database);
    assert!(!unknown.is_empty(), "fixture produced no unknown type code");
    for (code, count) in &unknown {
        let needle = format!("unknown message type code {code}");
        let hits = summary
            .warnings
            .iter()
            .filter(|warning| warning.contains(&needle))
            .count();
        assert_eq!(hits, 1, "code {code} count {count}: {:?}", summary.warnings);
    }
    let deleted = deleted_source_ids(&source.database);
    assert!(!deleted.is_empty());
    assert_eq!(deleted_index_ids(&index), deleted);
    assert!(
        message_texts(&index)
            .iter()
            .any(|text| text == "pending-wal"),
        "pending WAL row was not indexed"
    );
    assert_eq!(stored_warnings(&index), summary.warnings);
    assert_eq!(
        meta_value(&index, "source_path").as_deref(),
        Some(source.database.to_str().expect("utf-8 path"))
    );
    let synced: i64 = meta_value(&index, "last_sync_unix")
        .expect("last_sync_unix")
        .parse()
        .expect("last_sync_unix integer");
    assert!(
        synced >= started && synced <= finished,
        "{synced} not in {started}..={finished}"
    );
    assert_eq!(meta_value(&index, "schema_version").as_deref(), Some("1"));
}

#[test]
fn second_sync_reports_no_row_changes_until_a_message_is_edited() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    install_preferences(home.path(), &source.preferences);
    point_source_at(home.path(), &source.database, None);
    let first = run_sync(home.path(), &["sync"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let indexed = message_rows(&index_db(home.path()));
    assert!(!indexed.is_empty());

    let again = run_sync(home.path(), &["sync"]);
    assert_eq!(again.code, 0, "{}", again.stderr);
    let same = parse_summary(&again.stdout);
    assert_eq!(same.added, 0, "{}", again.stdout);
    assert_eq!(same.updated, 0, "{}", again.stdout);
    assert_eq!(same.removed, 0, "{}", again.stdout);
    assert_eq!(message_rows(&index_db(home.path())), indexed);

    let target = indexed.keys().next().copied().expect("message");
    edit_message(&source._writer, target, "edited-for-sync").expect("edit");
    let before = source_hashes(&source.database);
    let edited = run_sync(home.path(), &["sync"]);
    assert_eq!(edited.code, 0, "{}", edited.stderr);
    assert_eq!(source_hashes(&source.database), before);
    let delta = parse_summary(&edited.stdout);
    assert_eq!(delta.added, 0, "{}", edited.stdout);
    assert_eq!(delta.updated, 1, "{}", edited.stdout);
    assert_eq!(delta.removed, 0, "{}", edited.stdout);
    assert!(
        message_texts(&index_db(home.path()))
            .iter()
            .any(|text| text == "edited-for-sync")
    );

    let prior = message_rows(&index_db(home.path()));
    let mut live: Vec<i64> = prior
        .iter()
        .filter(|(pk, (text, _, deleted))| **pk != target && *deleted == 0 && text.is_some())
        .map(|(pk, _)| *pk)
        .collect();
    assert!(
        live.len() >= 2,
        "need two indexed messages with text besides the edit"
    );
    let hard_pk = live.remove(0);
    let everyone_pk = live.remove(0);
    let (kept_text, kept_kind, _) = prior[&everyone_pk].clone();
    delete_for_me(&source._writer, hard_pk).expect("delete for me");
    delete_for_everyone(&source._writer, everyone_pk).expect("delete for everyone");
    let before = source_hashes(&source.database);

    let changed = run_sync(home.path(), &["sync"]);

    assert_eq!(changed.code, 0, "{}", changed.stderr);
    assert_eq!(source_hashes(&source.database), before);
    let summary = parse_summary(&changed.stdout);
    // One source row is gone. The delete-for-everyone row stays, with its stored
    // text and kind, and only its deleted flag changes.
    assert_eq!(
        (summary.added, summary.updated, summary.removed),
        (0, 1, 1),
        "{}",
        changed.stdout
    );
    let after = message_rows(&index_db(home.path()));
    assert!(!after.contains_key(&hard_pk), "delete-for-me row remains");
    let (text, kind, deleted) = &after[&everyone_pk];
    assert_eq!(*deleted, 1);
    assert_eq!(text, &kept_text);
    assert_eq!(kind, &kept_kind);
}

#[test]
fn missing_preferences_plist_is_warned_and_stored() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let summary = parse_summary(&ran.stdout);
    assert_eq!(
        summary
            .warnings
            .iter()
            .filter(|warning| warning.as_str() == "preferences plist missing")
            .count(),
        1,
        "{:?}",
        summary.warnings
    );
    assert!(
        ran.stdout
            .lines()
            .any(|line| line == "warning: preferences plist missing"),
        "{}",
        ran.stdout
    );
    assert_eq!(stored_warnings(&index_db(home.path())), summary.warnings);
}

#[test]
fn mismatched_schema_version_is_rebuilt() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);
    let first = run_sync(home.path(), &["sync", "--full"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let index = index_db(home.path());
    {
        let conn = Connection::open(&index).expect("open index");
        conn.execute(
            "UPDATE meta SET value = '999' WHERE key = 'schema_version'",
            [],
        )
        .expect("bump version");
        conn.execute("INSERT INTO meta (key, value) VALUES ('probe', 'old')", [])
            .expect("probe");
    }
    assert_eq!(meta_value(&index, "schema_version").as_deref(), Some("999"));

    let ran = run_sync(home.path(), &["sync"]);
    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert_eq!(meta_value(&index, "schema_version").as_deref(), Some("1"));
    assert_eq!(meta_value(&index, "probe"), None);
    let expected_chats = source_chat_ids(&source.database);
    assert_eq!(
        message_ids(&index),
        source_message_ids(&source.database, &expected_chats)
    );
}

#[test]
fn corrupt_previous_index_is_rebuilt_and_warned() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);
    fs::write(index_db(home.path()), b"not a database").expect("corrupt index");
    let before = source_hashes(&source.database);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert_eq!(source_hashes(&source.database), before);
    let summary = parse_summary(&ran.stdout);
    assert!(
        summary
            .warnings
            .iter()
            .any(|warning| warning.contains("previous index unreadable")),
        "{:?}",
        summary.warnings
    );
    assert_eq!(stored_warnings(&index_db(home.path())), summary.warnings);
    let expected_chats = source_chat_ids(&source.database);
    assert_eq!(
        message_ids(&index_db(home.path())),
        source_message_ids(&source.database, &expected_chats)
    );
}

#[test]
fn excluded_chat_is_absent_and_unknown_scope_name_is_warned() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    let excluded = group_jid(&source.database);
    point_source_at(
        home.path(),
        &source.database,
        Some(&[excluded.as_str(), "no-such-chat-name"]),
    );

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    let summary = parse_summary(&ran.stdout);
    let index = index_db(home.path());
    assert!(
        !chat_jids(&index).contains(&excluded),
        "excluded chat remains: {:?}",
        chat_jids(&index)
    );
    let expected_chats = source_chat_ids(&source.database);
    let excluded_pk = chat_pk_for_jid(&source.database, &excluded);
    let mut kept_chats = expected_chats.clone();
    assert!(kept_chats.remove(&excluded_pk));
    assert_eq!(chat_ids(&index), kept_chats);
    let messages = source_message_ids(&source.database, &kept_chats);
    assert_eq!(message_ids(&index), messages);
    assert_eq!(summary.chats, i64::try_from(kept_chats.len()).unwrap());
    assert_eq!(summary.added, i64::try_from(messages.len()).unwrap());
    assert_eq!(
        summary
            .warnings
            .iter()
            .filter(|warning| warning.as_str() == "unknown scope name: no-such-chat-name")
            .count(),
        1,
        "{:?}",
        summary.warnings
    );
    assert_eq!(stored_warnings(&index), summary.warnings);
}

#[test]
fn missing_optional_column_indexes_with_a_warning() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 17,
        drop_optional: vec!["ZWAMESSAGE.ZFROMJID".to_string()],
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);
    let before = source_hashes(&source.database);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert_eq!(source_hashes(&source.database), before);
    let summary = parse_summary(&ran.stdout);
    assert_eq!(
        summary
            .warnings
            .iter()
            .filter(|warning| warning.as_str() == "missing optional column ZWAMESSAGE.ZFROMJID")
            .count(),
        1,
        "{:?}",
        summary.warnings
    );
    let expected_chats = source_chat_ids(&source.database);
    assert_eq!(
        message_ids(&index_db(home.path())),
        source_message_ids(&source.database, &expected_chats)
    );
    assert_eq!(stored_warnings(&index_db(home.path())), summary.warnings);
}

#[test]
fn missing_database_exits_1() {
    let home = TempDir::new().expect("home");

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 1, "stdout:\n{}", ran.stdout);
    assert!(
        ran.stderr.contains("source.path"),
        "stderr should name source.path:\n{}",
        ran.stderr
    );
    for location in known_locations(home.path()) {
        let text = location.display().to_string();
        assert!(ran.stderr.contains(&text), "missing {text}\n{}", ran.stderr);
    }
    assert!(!index_db(home.path()).exists());
}

#[test]
fn invalid_config_exits_1() {
    let home = TempDir::new().expect("home");
    let dir = wame::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    fs::write(dir.join("config.toml"), "not_a_key = true\n").expect("config");

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 1, "stdout:\n{}", ran.stdout);
    assert!(
        ran.stderr.contains("not_a_key"),
        "stderr should name the unknown key:\n{}",
        ran.stderr
    );
}

/// Also pins the tray contract (specs/002-wame-tray FR-013): wame-tray maps stderr
/// containing "another sync is running" to its "Sync already running" state.
#[test]
fn another_sync_exits_1() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);
    let lock_path = wame::cli::paths::app_dir_in(home.path()).join("index.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .expect("lock file");
    lock.try_lock().expect("take index lock");
    let before = source_hashes(&source.database);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(
        ran.code, 1,
        "stdout:\n{}\nstderr:\n{}",
        ran.stdout, ran.stderr
    );
    assert!(
        ran.stderr.contains("another sync is running"),
        "stderr:\n{}",
        ran.stderr
    );
    assert_eq!(source_hashes(&source.database), before);
    assert!(!index_db(home.path()).exists());
    drop(lock);
}

#[test]
fn unreadable_database_exits_2() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database, None);
    let before = source_hashes(&source.database);
    let original = fs::metadata(&source.database)
        .expect("metadata")
        .permissions()
        .mode();
    let _restore = RestoreMode {
        path: &source.database,
        mode: original,
    };
    fs::set_permissions(&source.database, fs::Permissions::from_mode(0o000)).expect("chmod");
    let denied = File::open(&source.database).expect_err("mode 000");
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 2, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("Permission denied"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(&source.database.display().to_string()),
        "stderr should name the denied path:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(FULL_DISK_ACCESS),
        "stderr:\n{}",
        ran.stderr
    );
    drop(_restore);
    assert_eq!(source_hashes(&source.database), before);
    assert!(snapshot_names(home.path()).is_empty());
}

#[test]
fn unreadable_source_directory_exits_2() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("source dir");
    let fixture = build(
        root.path(),
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    point_source_at(home.path(), &fixture.chat_storage, None);
    let original = fs::metadata(root.path())
        .expect("metadata")
        .permissions()
        .mode();
    let _restore = RestoreMode {
        path: root.path(),
        mode: original,
    };
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o000)).expect("chmod dir");
    let denied = fs::metadata(&fixture.chat_storage).expect_err("traverse");
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 2, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("not readable"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr
            .contains(&fixture.chat_storage.display().to_string()),
        "stderr should name the denied path:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(FULL_DISK_ACCESS),
        "stderr:\n{}",
        ran.stderr
    );
    drop(_restore);
    assert!(snapshot_names(home.path()).is_empty());
}

#[test]
fn missing_required_column_exits_3_and_keeps_the_old_index() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: Some("ZWAMESSAGE.ZTEXT".to_string()),
    });
    point_source_at(home.path(), &source.database, None);
    let index = index_db(home.path());
    {
        let conn = wame::index::open_writer(&index).expect("index");
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('probe', 'intact')",
            [],
        )
        .expect("probe");
    }
    let before_index = fs::read(&index).expect("index bytes");
    let before_source = source_hashes(&source.database);

    let ran = run_sync(home.path(), &["sync"]);

    assert_eq!(ran.code, 3, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("ZWAMESSAGE.ZTEXT"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(SCHEMA_MISMATCH_FIX),
        "stderr:\n{}",
        ran.stderr
    );
    assert_eq!(fs::read(&index).expect("index bytes"), before_index);
    assert_eq!(meta_value(&index, "probe").as_deref(), Some("intact"));
    assert_eq!(source_hashes(&source.database), before_source);
    assert!(snapshot_names(home.path()).is_empty());
}

#[test]
fn inconsistent_snapshot_exits_4_and_keeps_the_old_index() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("source dir");
    let database = root.path().join("ChatStorage.sqlite");
    write_corrupt_database(&database);
    let opened = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("corrupt file still opens");
    let checked = pragma_quick_check(&opened);
    assert!(
        checked != Ok(vec!["ok".to_string()]),
        "oracle database passed quick_check: {checked:?}"
    );
    drop(opened);
    point_source_at(home.path(), &database, None);
    let index = index_db(home.path());
    {
        let conn = wame::index::open_writer(&index).expect("index");
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('probe', 'intact')",
            [],
        )
        .expect("probe");
    }
    let before_index = fs::read(&index).expect("index bytes");
    let before_source = fs::read(&database).expect("source bytes");
    let started = Instant::now();

    let ran = run_sync(home.path(), &["sync"]);

    let elapsed = started.elapsed();
    assert_eq!(ran.code, 4, "stderr:\n{}", ran.stderr);
    assert_eq!(ran.stderr.trim(), INCONSISTENT_COPY);
    assert!(
        elapsed >= Duration::from_secs(4),
        "expected 3 attempts 2s apart, took {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(12),
        "retries ran too long: {elapsed:?}"
    );
    assert_eq!(fs::read(&database).expect("source bytes"), before_source);
    assert_eq!(fs::read(&index).expect("index bytes"), before_index);
    assert_eq!(meta_value(&index, "probe").as_deref(), Some("intact"));
    assert!(snapshot_names(home.path()).is_empty());
}

fn run_sync(home: &Path, args: &[&str]) -> Ran {
    let mut cmd = Command::cargo_bin("wame").expect("wame binary");
    cmd.args(args);
    cmd.env("HOME", home);
    let asserted = cmd.assert();
    let output = asserted.get_output();
    let code = output.status.code().expect("exit status");
    Ran {
        code,
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn parse_summary(stdout: &str) -> Summary {
    let mut chats = None;
    let mut added = None;
    let mut updated = None;
    let mut removed = None;
    let mut duration_ms = None;
    let mut warnings = Vec::new();
    for line in stdout.lines() {
        if let Some(text) = line.strip_prefix("warning: ") {
            warnings.push(text.to_string());
            continue;
        }
        let (key, value) = line
            .split_once(": ")
            .unwrap_or_else(|| panic!("unexpected summary line {line:?}\n{stdout}"));
        match key {
            "chats" => chats = Some(parse_i64(value)),
            "messages added" => added = Some(parse_i64(value)),
            "messages updated" => updated = Some(parse_i64(value)),
            "messages removed" => removed = Some(parse_i64(value)),
            "duration_ms" => duration_ms = Some(parse_u128(value)),
            _ => panic!("unexpected summary field {key:?}\n{stdout}"),
        }
    }
    Summary {
        chats: chats.expect("chats"),
        added: added.expect("messages added"),
        updated: updated.expect("messages updated"),
        removed: removed.expect("messages removed"),
        duration_ms: duration_ms.expect("duration_ms"),
        warnings,
    }
}

fn parse_i64(value: &str) -> i64 {
    value
        .parse()
        .unwrap_or_else(|_| panic!("not an integer: {value}"))
}

fn parse_u128(value: &str) -> u128 {
    value
        .parse()
        .unwrap_or_else(|_| panic!("not an integer: {value}"))
}

fn held_source(options: &Options) -> HeldSource {
    let root = TempDir::new().expect("fixture dir");
    let fixture = build(root.path(), options).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    if options.drop_required.is_none() {
        let chat_pk = writer
            .query_row(
                "SELECT \"Z_PK\" FROM \"ZWACHATSESSION\" WHERE \"ZSESSIONTYPE\" = 0 ORDER BY \"Z_PK\"",
                [],
                |row| row.get(0),
            )
            .expect("direct chat");
        insert_message(
            &writer,
            &NewMessage {
                chat_pk,
                text: Some("pending-wal".to_string()),
                is_from_me: false,
                cocoa_date: 700_000_000.0,
                from_jid: None,
                group_member: None,
                message_type: Some(0),
                stanza_id: None,
                push_name: None,
                media_item: None,
                parent_message: None,
            },
        )
        .expect("pending insert");
    }
    let wal = sidecar(&fixture.chat_storage, "-wal");
    if options.drop_required.is_none() {
        assert!(wal.is_file(), "pending WAL missing at {}", wal.display());
        assert!(
            fs::metadata(&wal).expect("wal metadata").len() > 0,
            "pending WAL is empty"
        );
    }
    HeldSource {
        database: fixture.chat_storage,
        preferences: fixture.preferences,
        _writer: writer,
        _root: root,
    }
}

fn point_source_at(home: &Path, database: &Path, exclude_chats: Option<&[&str]>) {
    let dir = wame::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    let mut text = format!("[source]\npath = {path}\n");
    if let Some(chats) = exclude_chats {
        text.push_str("\n[scope]\nexclude_chats = [");
        for (index, chat) in chats.iter().enumerate() {
            if index > 0 {
                text.push_str(", ");
            }
            text.push_str(&toml_basic_string(chat));
        }
        text.push_str("]\n");
    }
    fs::write(dir.join("config.toml"), text).expect("config");
}

fn install_preferences(home: &Path, plist: &Path) {
    let dest = preferences_path(home);
    fs::create_dir_all(dest.parent().expect("preferences parent")).expect("preferences dir");
    fs::copy(plist, &dest).expect("copy plist");
}

fn preferences_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("Library")
        .join("Preferences")
        .join("group.net.whatsapp.WhatsApp.shared.plist")
}

fn own_jid_from_plist(path: &Path) -> String {
    let text =
        fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let key = "<key>OwnJabberID</key>";
    let at = text.find(key).expect("OwnJabberID key");
    let rest = &text[at + key.len()..];
    let open = "<string>";
    let close = "</string>";
    let start = rest.find(open).expect("OwnJabberID string");
    let end = rest.find(close).expect("OwnJabberID end");
    rest[start + open.len()..end].to_string()
}

fn index_db(home: &Path) -> PathBuf {
    wame::cli::paths::app_dir_in(home).join("index.db")
}

fn open_read(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", path.display()))
}

fn source_chat_ids(database: &Path) -> BTreeSet<i64> {
    let conn = open_read(database);
    query_i64_set(
        &conn,
        "SELECT \"Z_PK\" FROM \"ZWACHATSESSION\" \
         WHERE \"Z_PK\" IS NOT NULL AND \"ZCONTACTJID\" IS NOT NULL \
           AND \"ZSESSIONTYPE\" IS NOT NULL AND \"ZPARTNERNAME\" IS NOT NULL \
         ORDER BY \"Z_PK\"",
    )
}

fn source_message_ids(database: &Path, chats: &BTreeSet<i64>) -> BTreeSet<i64> {
    let conn = open_read(database);
    let ids = query_pairs(
        &conn,
        "SELECT \"Z_PK\", \"ZCHATSESSION\" FROM \"ZWAMESSAGE\" \
         WHERE \"Z_PK\" IS NOT NULL AND \"ZCHATSESSION\" IS NOT NULL \
           AND \"ZMESSAGEDATE\" IS NOT NULL",
    );
    ids.into_iter()
        .filter(|(_, chat)| chats.contains(chat))
        .map(|(id, _)| id)
        .collect()
}

fn unknown_type_counts(database: &Path) -> BTreeMap<i64, i64> {
    let conn = open_read(database);
    let mut stmt = conn
        .prepare(
            "SELECT \"ZMESSAGETYPE\", COUNT(*) FROM \"ZWAMESSAGE\" \
             WHERE \"ZMESSAGETYPE\" IS NOT NULL GROUP BY \"ZMESSAGETYPE\"",
        )
        .expect("prepare types");
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .expect("query types");
    let mut counts = BTreeMap::new();
    for row in rows {
        let (code, count) = row.expect("type row");
        if !KNOWN_MESSAGE_TYPES.contains(&code) {
            counts.insert(code, count);
        }
    }
    counts
}

fn deleted_source_ids(database: &Path) -> BTreeSet<i64> {
    let conn = open_read(database);
    query_i64_set(
        &conn,
        "SELECT \"Z_PK\" FROM \"ZWAMESSAGE\" WHERE \"ZMESSAGETYPE\" = 14",
    )
}

fn group_jid(database: &Path) -> String {
    let conn = open_read(database);
    conn.query_row(
        "SELECT \"ZCONTACTJID\" FROM \"ZWACHATSESSION\" WHERE \"ZSESSIONTYPE\" = 1",
        [],
        |row| row.get(0),
    )
    .expect("group jid")
}

fn chat_pk_for_jid(database: &Path, jid: &str) -> i64 {
    let conn = open_read(database);
    conn.query_row(
        "SELECT \"Z_PK\" FROM \"ZWACHATSESSION\" WHERE \"ZCONTACTJID\" = ?1",
        [jid],
        |row| row.get(0),
    )
    .expect("chat pk")
}

fn chat_ids(index: &Path) -> BTreeSet<i64> {
    let conn = open_read(index);
    query_i64_set(&conn, "SELECT id FROM chat ORDER BY id")
}

fn chat_jids(index: &Path) -> BTreeSet<String> {
    let conn = open_read(index);
    let mut stmt = conn.prepare("SELECT jid FROM chat").expect("prepare jids");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query jids");
    rows.map(|row| row.expect("jid")).collect()
}

fn message_ids(index: &Path) -> BTreeSet<i64> {
    message_rows(index).into_keys().collect()
}

fn message_rows(index: &Path) -> BTreeMap<i64, (Option<String>, String, i64)> {
    let conn = open_read(index);
    let mut stmt = conn
        .prepare("SELECT id, text, kind, deleted FROM message")
        .expect("prepare messages");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .expect("query messages");
    rows.map(|row| {
        let (id, text, kind, deleted) = row.expect("message");
        (id, (text, kind, deleted))
    })
    .collect()
}

fn message_texts(index: &Path) -> Vec<String> {
    message_rows(index)
        .into_values()
        .filter_map(|(text, _, _)| text)
        .collect()
}

fn deleted_index_ids(index: &Path) -> BTreeSet<i64> {
    message_rows(index)
        .into_iter()
        .filter(|(_, (_, _, deleted))| *deleted != 0)
        .map(|(id, _)| id)
        .collect()
}

fn me_jids(index: &Path) -> BTreeSet<String> {
    let conn = open_read(index);
    let mut stmt = conn
        .prepare("SELECT jid FROM person WHERE is_me != 0")
        .expect("prepare me");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query me");
    rows.map(|row| row.expect("jid")).collect()
}

fn meta_value(index: &Path, key: &str) -> Option<String> {
    let conn = open_read(index);
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .ok()
}

fn stored_warnings(index: &Path) -> Vec<String> {
    let json = meta_value(index, "warnings").expect("warnings meta");
    serde_json::from_str(&json).unwrap_or_else(|err| panic!("warnings json {json}: {err}"))
}

fn query_i64_set(conn: &Connection, sql: &str) -> BTreeSet<i64> {
    let mut stmt = conn
        .prepare(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    let rows = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    rows.map(|row| row.expect("id")).collect()
}

fn query_pairs(conn: &Connection, sql: &str) -> Vec<(i64, i64)> {
    let mut stmt = conn
        .prepare(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    rows.map(|row| row.expect("pair")).collect()
}

fn source_hashes(database: &Path) -> (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) {
    (
        file_digest(database).expect("database bytes"),
        file_digest(&sidecar(database, "-wal")),
        file_digest(&sidecar(database, "-shm")),
    )
}

fn file_digest(path: &Path) -> Option<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Some(Sha256::digest(&bytes).to_vec()),
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => panic!("read {}: {err}", path.display()),
    }
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.file_name().expect("file name").to_os_string();
    name.push(suffix);
    database.with_file_name(name)
}

fn snapshot_names(home: &Path) -> Vec<String> {
    let app = wame::cli::paths::app_dir_in(home);
    let mut names = Vec::new();
    let entries = match fs::read_dir(&app) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return names,
        Err(err) => panic!("read {}: {err}", app.display()),
    };
    for entry in entries {
        let entry = entry.expect("app dir entry");
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("snapshot-") {
            names.push(name.into_owned());
        }
    }
    names.sort();
    names
}

fn known_locations(home: &Path) -> [PathBuf; 3] {
    [
        home.join("Library")
            .join("Group Containers")
            .join("group.net.whatsapp.WhatsApp.shared")
            .join("ChatStorage.sqlite"),
        home.join("Library")
            .join("Containers")
            .join("com.whatsapp")
            .join("Data")
            .join("Library")
            .join("Application Support")
            .join("WhatsApp")
            .join("ChatStorage.sqlite"),
        home.join("Library")
            .join("Containers")
            .join("desktop.WhatsApp")
            .join("Data")
            .join("Library")
            .join("Application Support")
            .join("WhatsApp")
            .join("ChatStorage.sqlite"),
    ]
}

fn toml_basic_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unix_seconds(time: SystemTime) -> i64 {
    i64::try_from(
        time.duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_secs(),
    )
    .expect("unix seconds fit")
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
    for suffix in ["-wal", "-shm"] {
        let sidecar = sidecar(path, suffix);
        if sidecar.exists() {
            fs::remove_file(sidecar).expect("remove sidecar");
        }
    }
    let mut bytes = fs::read(path).expect("read db");
    assert!(bytes.len() > 100, "database header is missing");
    let pages = u32::from_be_bytes(bytes[28..32].try_into().expect("page count"));
    bytes[28..32].copy_from_slice(&pages.saturating_add(10).to_be_bytes());
    fs::write(path, &bytes).expect("write corrupt db");
}

fn pragma_quick_check(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare("PRAGMA quick_check")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect()
}
