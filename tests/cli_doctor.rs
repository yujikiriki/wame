#[allow(dead_code)]
mod support;

use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use support::fixture::{NewMessage, Options, build, insert_message, open_writer};
use tempfile::TempDir;

const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

const CHECKS: [&str; 4] = ["database", "readable", "layout", "index"];

struct Ran {
    code: i32,
    stdout: String,
}

struct HeldSource {
    _root: TempDir,
    database: PathBuf,
    wal: PathBuf,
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
fn missing_database_lists_locations_and_fails() {
    let home = TempDir::new().expect("home");
    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    assert_four_checks(&ran.stdout);
    let database = check_line(&ran.stdout, "database");
    assert!(database.starts_with("database: FAIL"), "{database}");
    assert!(
        database.contains("source.path"),
        "fix should name source.path: {database}"
    );
    let mut previous = 0;
    for location in known_locations(home.path()) {
        let text = location.display().to_string();
        let found = database
            .find(&text)
            .unwrap_or_else(|| panic!("missing {text}\n{database}"));
        assert!(
            found >= previous,
            "locations are not in search order\n{database}"
        );
        previous = found + text.len();
    }
    assert!(
        !ran.stdout.contains("Full Disk Access"),
        "a missing file is not a permission denial\n{}",
        ran.stdout
    );
}

#[test]
fn unreadable_database_reports_full_disk_access_and_skips_settings_under_test() {
    let home = TempDir::new().expect("home");
    let open_dir = TempDir::new().expect("open dir");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    let (bin, log) = install_fake_open(open_dir.path());
    let before = file_hashes(&source.database, &source.wal);
    let original = fs::metadata(&source.database)
        .expect("metadata")
        .permissions()
        .mode();
    let _restore = RestoreMode {
        path: &source.database,
        mode: original,
    };
    fs::set_permissions(&source.database, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let denied = File::open(&source.database).expect_err("mode 000 should not be readable");
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);

    let ran = run_doctor(home.path(), true, Some((&bin, &log)));

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    assert_four_checks(&ran.stdout);
    assert!(
        check_line(&ran.stdout, "database").starts_with("database: ok"),
        "{}",
        ran.stdout
    );
    let readable = check_line(&ran.stdout, "readable");
    assert!(readable.starts_with("readable: FAIL"), "{readable}");
    assert!(
        readable.contains("Full Disk Access"),
        "missing Full Disk Access steps: {readable}"
    );
    assert!(
        readable.contains("Privacy & Security"),
        "missing Settings path: {readable}"
    );
    assert!(
        !log.exists(),
        "WA_MCP_TEST must not launch the Settings pane; open recorded {:?}",
        fs::read_to_string(&log).ok()
    );
    drop(_restore);
    assert_eq!(
        file_hashes(&source.database, &source.wal),
        before,
        "unreadable source bytes changed"
    );
}

#[test]
fn unreadable_database_opens_settings_when_not_under_test() {
    let home = TempDir::new().expect("home");
    let open_dir = TempDir::new().expect("open dir");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    let (bin, log) = install_fake_open(open_dir.path());
    let original = fs::metadata(&source.database)
        .expect("metadata")
        .permissions()
        .mode();
    let _restore = RestoreMode {
        path: &source.database,
        mode: original,
    };
    fs::set_permissions(&source.database, fs::Permissions::from_mode(0o000)).expect("chmod 000");

    let ran = run_doctor(home.path(), false, Some((&bin, &log)));

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    let recorded = fs::read_to_string(&log)
        .unwrap_or_else(|err| panic!("open was not invoked ({err}); stdout:\n{}", ran.stdout));
    assert_eq!(recorded, format!("{SETTINGS_URL}\n"));
}

#[test]
fn schema_mismatch_fails_layout_and_leaves_source_and_wal_unchanged() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: Some("ZWAMESSAGE.ZTEXT".to_string()),
    });
    point_source_at(home.path(), &source.database);
    create_index(home.path(), None);
    let before = file_hashes(&source.database, &source.wal);

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    assert_four_checks(&ran.stdout);
    assert!(
        check_line(&ran.stdout, "database").starts_with("database: ok"),
        "{}",
        ran.stdout
    );
    assert!(
        check_line(&ran.stdout, "readable").starts_with("readable: ok"),
        "{}",
        ran.stdout
    );
    let layout = check_line(&ran.stdout, "layout");
    assert!(layout.starts_with("layout: FAIL"), "{layout}");
    assert!(
        layout.contains("ZWAMESSAGE.ZTEXT"),
        "layout failure should name the missing required column: {layout}"
    );
    assert_eq!(file_hashes(&source.database, &source.wal), before);
    assert!(
        snapshot_names(home.path()).is_empty(),
        "snapshot copy was left behind: {:?}",
        snapshot_names(home.path())
    );
}

#[test]
fn healthy_setup_passes_with_index_age() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    let started = SystemTime::now();
    let synced = unix_seconds(started) - 10_000;
    create_index(home.path(), Some(synced));

    let ran = run_doctor(home.path(), true, None);
    let finished = SystemTime::now();

    assert_eq!(ran.code, 0, "{}", ran.stdout);
    assert_four_checks(&ran.stdout);
    assert!(
        !ran.stdout.lines().any(|line| line.contains("FAIL")),
        "{}",
        ran.stdout
    );
    let database = check_line(&ran.stdout, "database");
    assert!(
        database.contains(&source.database.display().to_string()),
        "{database}"
    );
    assert_eq!(check_line(&ran.stdout, "readable"), "readable: ok");
    assert_eq!(check_line(&ran.stdout, "layout"), "layout: ok");
    assert!(
        warning_lines(&ran.stdout).is_empty(),
        "complete layout should not warn: {}",
        ran.stdout
    );
    let age = age_seconds(check_line(&ran.stdout, "index"));
    let elapsed = unix_seconds(finished) - unix_seconds(started);
    assert!(
        (10_000..10_000 + elapsed + 2).contains(&age),
        "age {age}s is outside 10000..={}; stdout:\n{}",
        10_000 + elapsed + 2,
        ran.stdout
    );
    assert!(
        snapshot_names(home.path()).is_empty(),
        "snapshot copy was left behind: {:?}",
        snapshot_names(home.path())
    );
}

#[test]
fn source_and_wal_sha256_stay_unchanged_after_doctor() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    create_index(home.path(), None);
    let before = file_hashes(&source.database, &source.wal);
    assert_ne!(
        before.0, before.1,
        "main and WAL hashes match; the WAL is not an independent file"
    );

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 0, "{}", ran.stdout);
    assert_eq!(
        file_hashes(&source.database, &source.wal),
        before,
        "doctor changed the WhatsApp database or its WAL"
    );
}

#[test]
fn missing_optional_column_warns_and_still_passes() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: vec!["ZWAMESSAGE.ZFROMJID".to_string()],
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    create_index(home.path(), None);

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 0, "{}", ran.stdout);
    assert_eq!(check_line(&ran.stdout, "layout"), "layout: ok");
    assert_eq!(
        warning_lines(&ran.stdout),
        vec!["warning: missing optional column ZWAMESSAGE.ZFROMJID".to_string()]
    );
}

#[test]
fn index_schema_version_mismatch_fails() {
    let home = TempDir::new().expect("home");
    let source = held_source(&Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    });
    point_source_at(home.path(), &source.database);
    let dir = wa_mcp::cli::paths::create_app_dir_in(home.path()).expect("app dir");
    let conn = wa_mcp::index::open_writer(&dir.join("index.db")).expect("index");
    conn.execute(
        "UPDATE meta SET value = '999' WHERE key = 'schema_version'",
        [],
    )
    .expect("bump schema version");
    drop(conn);

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    let index = check_line(&ran.stdout, "index");
    assert!(index.starts_with("index: FAIL"), "{index}");
    assert!(index.contains("999"), "{index}");
    assert!(
        index.contains("sync --full"),
        "index failure should say how to fix it: {index}"
    );
}

#[test]
fn read_only_source_directory_still_passes_layout() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("source dir");
    let fixture = build(root.path(), &complete_options()).expect("fixture");
    point_source_at(home.path(), &fixture.chat_storage);
    create_index(home.path(), None);
    let before = directory_names(root.path());
    let original = fs::metadata(root.path())
        .expect("source dir metadata")
        .permissions()
        .mode();
    let restore = RestoreMode {
        path: root.path(),
        mode: original,
    };
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o555)).expect("chmod 0555");

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 0, "{}", ran.stdout);
    assert_eq!(check_line(&ran.stdout, "layout"), "layout: ok");
    assert_eq!(
        directory_names(root.path()),
        before,
        "doctor changed the source directory listing"
    );
    drop(restore);
}

#[test]
fn malformed_config_fails_and_names_config_toml() {
    let home = TempDir::new().expect("home");
    let config = write_config_text(home.path(), "[\nnot toml");
    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    assert_four_checks(&ran.stdout);
    let database = check_line(&ran.stdout, "database");
    assert!(database.starts_with("database: FAIL"), "{database}");
    assert!(database.contains("config.toml"), "{database}");
    assert!(
        database.contains(&config.display().to_string()),
        "{database}"
    );
}

#[test]
fn unknown_config_key_fails_and_names_the_key() {
    let home = TempDir::new().expect("home");
    let config = write_config_text(home.path(), "[source]\nnot_a_real_key = \"x\"\n");
    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    let database = check_line(&ran.stdout, "database");
    assert!(database.starts_with("database: FAIL"), "{database}");
    assert!(database.contains("config.toml"), "{database}");
    assert!(database.contains("not_a_real_key"), "{database}");
    assert!(
        database.contains(&config.display().to_string()),
        "{database}"
    );
}

#[test]
fn missing_index_fails_and_names_sync() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("source");
    let fixture = build(root.path(), &complete_options()).expect("fixture");
    point_source_at(home.path(), &fixture.chat_storage);

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    let index = check_line(&ran.stdout, "index");
    assert!(index.starts_with("index: FAIL"), "{index}");
    assert!(index.contains("wa-mcp sync"), "{index}");
}

#[test]
fn garbage_index_fails() {
    let home = TempDir::new().expect("home");
    let root = TempDir::new().expect("source");
    let fixture = build(root.path(), &complete_options()).expect("fixture");
    point_source_at(home.path(), &fixture.chat_storage);
    let index_path = wa_mcp::cli::paths::app_dir_in(home.path()).join("index.db");
    fs::write(&index_path, b"this is not a sqlite database").expect("garbage index");

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(ran.code, 1, "{}", ran.stdout);
    let index = check_line(&ran.stdout, "index");
    assert!(index.starts_with("index: FAIL"), "{index}");
}

#[test]
fn missing_app_dir_is_created_0700_and_snapshot_is_removed() {
    let home = TempDir::new().expect("home");
    let db_dir = home
        .path()
        .join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared");
    fs::create_dir_all(&db_dir).expect("known location");
    build(&db_dir, &complete_options()).expect("fixture");
    let app = wa_mcp::cli::paths::app_dir_in(home.path());
    assert!(!app.exists(), "app dir should not exist before doctor");

    let ran = run_doctor(home.path(), true, None);

    assert_eq!(check_line(&ran.stdout, "layout"), "layout: ok");
    assert!(
        app.is_dir(),
        "doctor did not create the app dir\n{}",
        ran.stdout
    );
    let mode = fs::metadata(&app)
        .expect("app metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "app dir mode is {mode:o}");
    assert!(
        snapshot_names(home.path()).is_empty(),
        "snapshot copy was left behind: {:?}",
        snapshot_names(home.path())
    );
}

fn complete_options() -> Options {
    Options {
        messages: 1,
        drop_optional: Vec::new(),
        drop_required: None,
    }
}

fn write_config_text(home: &Path, text: &str) -> PathBuf {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = dir.join("config.toml");
    fs::write(&path, text).expect("config");
    path
}

fn directory_names(dir: &Path) -> Vec<Vec<u8>> {
    let mut names = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
        .map(|entry| entry.expect("entry").file_name().as_bytes().to_vec())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn run_doctor(home: &Path, under_test: bool, fake_open: Option<(&Path, &Path)>) -> Ran {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.arg("doctor");
    cmd.env("HOME", home);
    if under_test {
        cmd.env("WA_MCP_TEST", "1");
    } else {
        cmd.env_remove("WA_MCP_TEST");
    }
    if let Some((bin, log)) = fake_open {
        cmd.env("PATH", bin);
        cmd.env("OPEN_LOG", log);
    }
    let asserted = cmd.assert();
    let output = asserted.get_output();
    let code = output.status.code().expect("exit status");
    let stdout = String::from_utf8(output.stdout.clone()).expect("utf-8 stdout");
    Ran { code, stdout }
}

fn held_source(options: &Options) -> HeldSource {
    let root = TempDir::new().expect("fixture dir");
    let fixture = build(root.path(), options).expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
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
    let wal = sidecar(&fixture.chat_storage, "-wal");
    assert!(wal.is_file(), "pending WAL missing at {}", wal.display());
    assert!(
        fs::metadata(&wal).expect("wal metadata").len() > 0,
        "pending WAL is empty"
    );
    HeldSource {
        database: fixture.chat_storage,
        wal,
        _writer: writer,
        _root: root,
    }
}

fn point_source_at(home: &Path, database: &Path) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let path = toml_basic_string(&database.display().to_string());
    fs::write(
        dir.join("config.toml"),
        format!("[source]\npath = {path}\n"),
    )
    .expect("config");
}

fn create_index(home: &Path, last_sync_unix: Option<i64>) {
    let dir = wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir");
    let conn = wa_mcp::index::open_writer(&dir.join("index.db")).expect("index");
    if let Some(synced) = last_sync_unix {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('last_sync_unix', ?1)",
            [synced.to_string()],
        )
        .expect("last sync");
    }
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

fn install_fake_open(root: &Path) -> (PathBuf, PathBuf) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let script = bin.join("open");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" > \"$OPEN_LOG\"\n",
    )
    .expect("script");
    let mut permissions = fs::metadata(&script)
        .expect("script metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod script");
    (bin, root.join("open.log"))
}

fn assert_four_checks(stdout: &str) {
    let found: Vec<&str> = stdout
        .lines()
        .filter_map(|line| {
            CHECKS
                .iter()
                .copied()
                .find(|name| line.starts_with(&format!("{name}:")))
        })
        .collect();
    assert_eq!(found, CHECKS, "{stdout}");
}

fn check_line<'a>(stdout: &'a str, name: &str) -> &'a str {
    stdout
        .lines()
        .find(|line| line.starts_with(&format!("{name}:")))
        .unwrap_or_else(|| panic!("missing {name} line\n{stdout}"))
}

fn warning_lines(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|line| line.starts_with("warning:"))
        .map(str::to_string)
        .collect()
}

fn age_seconds(line: &str) -> i64 {
    let rest = line
        .rsplit_once("age ")
        .unwrap_or_else(|| panic!("no age in {line}"))
        .1;
    assert!(
        rest.ends_with('s') && rest.len() > 1,
        "age must be whole seconds, got {line}"
    );
    let number = &rest[..rest.len() - 1];
    assert!(
        number.chars().all(|ch| ch.is_ascii_digit()),
        "age must be whole seconds, got {line}"
    );
    number.parse().expect("age seconds")
}

fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .expect("clock before unix epoch")
        .as_secs() as i64
}

fn file_hashes(database: &Path, wal: &Path) -> ([u8; 32], [u8; 32]) {
    (sha256(database), sha256(wal))
}

fn sha256(path: &Path) -> [u8; 32] {
    let bytes = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let digest = Sha256::digest(&bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let mut name = database.file_name().expect("file name").to_os_string();
    name.push(suffix);
    database.with_file_name(name)
}

fn snapshot_names(home: &Path) -> Vec<String> {
    let app = wa_mcp::cli::paths::app_dir_in(home);
    let mut names = Vec::new();
    let entries = fs::read_dir(&app).unwrap_or_else(|err| panic!("read {}: {err}", app.display()));
    for entry in entries {
        let entry = entry.expect("app dir entry");
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("snapshot-") {
            names.push(name.into_owned());
        }
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}
