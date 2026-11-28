//! `wa-mcp purge` (FR-033).
//!
//! Every run sets `HOME` on the child to a temp directory. Nothing here reads
//! the real home directory or calls `launchctl`, `open`, or `claude`.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use proptest::prelude::*;
use tempfile::TempDir;
use wa_mcp::cli::paths::create_app_dir_in;

const PROMPT: &str = "Delete index, snapshots and audit log? [y/N]";

const CONFIG_BYTES: &[u8] = b"timezone = \"UTC\"\n# keep-config\n";
const INDEX_BYTES: &[u8] = b"message text INDEX-SECRET-do-not-print";
const NEW_BYTES: &[u8] = b"message text NEW-SECRET-do-not-print";
const AUDIT_BYTES: &[u8] = b"{\"tool\":\"search\",\"count\":1}\n";
const LOCK_BYTES: &[u8] = b"lock";
const KEEPER_BYTES: &[u8] = b"notes-wal stays\n";
const PLAIN_SNAPSHOT_BYTES: &[u8] = b"not a snapshot directory\n";
const NESTED_BYTES: &[u8] = b"message text NESTED-SECRET-do-not-print";
const INSIDE_BYTES: &[u8] = b"other-dir stays\n";
const SNAPSHOT_DIR_BYTES: &[u8] = b"snapshot dir stays\n";
const SNAPSHOTS_DIR_BYTES: &[u8] = b"snapshots dir stays\n";
const NEAR_INDEX_BYTES: &[u8] = b"index.d stays\n";
const NEAR_LOCK_BYTES: &[u8] = b"index.lock.old stays\n";
const NEAR_AUDIT_BYTES: &[u8] = b"audit.json stays\n";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_purge(home: &Path, args: &[&str], stdin: &str) -> Ran {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.arg("purge");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.current_dir(home);
    cmd.write_stdin(stdin);
    let asserted = cmd.assert();
    let output = asserted.get_output();
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn app_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("wa-mcp")
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, bytes).expect("write");
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        names.push(entry.file_name().into_string().expect("utf-8 name"));
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err()
}

/// Files the contract says to delete, plus one leftover snapshot directory.
fn write_store(home: &Path) -> PathBuf {
    let app = create_app_dir_in(home).expect("app dir");
    write_file(&app.join("config.toml"), CONFIG_BYTES);
    write_file(&app.join("index.db"), INDEX_BYTES);
    write_file(&app.join("index.db-wal"), b"wal");
    write_file(&app.join("index.db-shm"), b"shm");
    write_file(&app.join("index.db-journal"), b"journal");
    write_file(&app.join("index.db.new"), NEW_BYTES);
    write_file(&app.join("index.db.new-wal"), b"new-wal");
    write_file(&app.join("index.db.new-shm"), b"new-shm");
    write_file(&app.join("index.db.new-journal"), b"new-journal");
    write_file(&app.join("index.lock"), LOCK_BYTES);
    write_file(&app.join("audit.jsonl"), AUDIT_BYTES);
    write_file(&app.join("notes-wal"), KEEPER_BYTES);
    write_file(&app.join("snapshot-not-a-dir"), PLAIN_SNAPSHOT_BYTES);
    write_file(&app.join("index.d"), NEAR_INDEX_BYTES);
    write_file(&app.join("index.lock.old"), NEAR_LOCK_BYTES);
    write_file(&app.join("audit.json"), NEAR_AUDIT_BYTES);
    write_file(&app.join("other-dir").join("inside.txt"), INSIDE_BYTES);
    write_file(&app.join("snapshot").join("kept.txt"), SNAPSHOT_DIR_BYTES);
    write_file(&app.join("snapshots").join("kept.txt"), SNAPSHOTS_DIR_BYTES);
    let snapshot = app.join("snapshot-7-11");
    write_file(&snapshot.join("nested").join("msg.txt"), NESTED_BYTES);
    fs::create_dir(app.join("snapshot-leftover")).expect("leftover snapshot");
    app
}

fn kept_names() -> Vec<String> {
    [
        "audit.json",
        "config.toml",
        "index.d",
        "index.lock.old",
        "notes-wal",
        "other-dir",
        "snapshot",
        "snapshot-not-a-dir",
        "snapshots",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn assert_kept(app: &Path) {
    assert_eq!(sorted_names(app), kept_names());
    assert_eq!(
        fs::read(app.join("config.toml")).expect("config"),
        CONFIG_BYTES
    );
    assert_eq!(
        fs::read(app.join("notes-wal")).expect("notes"),
        KEEPER_BYTES
    );
    assert_eq!(
        fs::read(app.join("snapshot-not-a-dir")).expect("plain snapshot name"),
        PLAIN_SNAPSHOT_BYTES
    );
    assert_eq!(
        fs::read(app.join("index.d")).expect("index.d"),
        NEAR_INDEX_BYTES
    );
    assert_eq!(
        fs::read(app.join("index.lock.old")).expect("lock old"),
        NEAR_LOCK_BYTES
    );
    assert_eq!(
        fs::read(app.join("audit.json")).expect("audit.json"),
        NEAR_AUDIT_BYTES
    );
    assert_eq!(
        fs::read(app.join("other-dir").join("inside.txt")).expect("inside"),
        INSIDE_BYTES
    );
    assert_eq!(
        fs::read(app.join("snapshot").join("kept.txt")).expect("snapshot dir"),
        SNAPSHOT_DIR_BYTES
    );
    assert_eq!(
        fs::read(app.join("snapshots").join("kept.txt")).expect("snapshots dir"),
        SNAPSHOTS_DIR_BYTES
    );
}

fn assert_secrets_unprinted(ran: &Ran) {
    for secret in [INDEX_BYTES, NEW_BYTES, NESTED_BYTES] {
        let text = std::str::from_utf8(secret).expect("ascii secret");
        assert!(
            !ran.stdout.contains(text),
            "stdout leaked message text\n{}",
            ran.stdout
        );
        assert!(
            !ran.stderr.contains(text),
            "stderr leaked message text\n{}",
            ran.stderr
        );
    }
}

fn assert_purged(home: &Path, ran: &Ran) {
    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_secrets_unprinted(ran);
    let app = app_dir(home);
    for name in [
        "index.db",
        "index.db-wal",
        "index.db-shm",
        "index.db-journal",
        "index.db.new",
        "index.db.new-wal",
        "index.db.new-shm",
        "index.db.new-journal",
        "index.lock",
        "audit.jsonl",
        "snapshot-7-11",
        "snapshot-leftover",
    ] {
        assert!(absent(&app.join(name)), "{name} still present");
    }
    assert_kept(&app);
}

#[test]
fn yes_deletes_index_family_snapshots_and_audit_log() {
    let home = TempDir::new().expect("temp home");
    let _app = write_store(home.path());

    let ran = run_purge(home.path(), &["--yes"], "n\n");

    assert_eq!(ran.stdout, "");
    assert_purged(home.path(), &ran);
}

#[test]
fn confirming_with_y_deletes_and_prints_only_the_prompt() {
    let home = TempDir::new().expect("temp home");
    write_store(home.path());

    let ran = run_purge(home.path(), &[], "y\n");

    assert_eq!(ran.stdout, format!("{PROMPT}\n"));
    assert_purged(home.path(), &ran);
}

#[test]
fn carriage_return_before_newline_still_counts_as_y() {
    let home = TempDir::new().expect("temp home");
    write_store(home.path());

    let ran = run_purge(home.path(), &[], "y\r\n");

    assert_eq!(ran.stdout, format!("{PROMPT}\n"));
    assert_purged(home.path(), &ran);
}

#[test]
fn declining_the_prompt_deletes_nothing() {
    let home = TempDir::new().expect("temp home");
    let app = write_store(home.path());
    let before = sorted_names(&app);

    let ran = run_purge(home.path(), &[], "n\n");

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(ran.stdout, format!("{PROMPT}\n"));
    assert!(
        ran.stderr.contains("not confirmed"),
        "stderr {}",
        ran.stderr
    );
    assert_eq!(sorted_names(&app), before);
    assert_eq!(fs::read(app.join("index.db")).expect("index"), INDEX_BYTES);
    assert_eq!(fs::read(app.join("index.db.new")).expect("new"), NEW_BYTES);
    assert_eq!(
        fs::read(app.join("audit.jsonl")).expect("audit"),
        AUDIT_BYTES
    );
    assert_eq!(
        fs::read(app.join("config.toml")).expect("config"),
        CONFIG_BYTES
    );
    assert_eq!(
        fs::read(app.join("snapshot-7-11").join("nested").join("msg.txt")).expect("nested"),
        NESTED_BYTES
    );
    assert!(app.join("snapshot-leftover").is_dir());
    assert_secrets_unprinted(&ran);
}

#[test]
fn only_exact_y_confirms() {
    for stdin in ["Y\n", "yes\n", " y\n", "y \n", "YES\n", "\n", ""] {
        let home = TempDir::new().expect("temp home");
        let app = write_store(home.path());
        let before = sorted_names(&app);

        let ran = run_purge(home.path(), &[], stdin);

        assert_eq!(
            ran.code, 1,
            "stdin {stdin:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert_eq!(ran.stdout, format!("{PROMPT}\n"), "stdin {stdin:?}");
        assert_eq!(sorted_names(&app), before, "stdin {stdin:?}");
        assert_eq!(
            fs::read(app.join("index.db")).expect("index"),
            INDEX_BYTES,
            "stdin {stdin:?}"
        );
        assert_eq!(
            fs::read(app.join("snapshot").join("kept.txt")).expect("snapshot dir"),
            SNAPSHOT_DIR_BYTES,
            "stdin {stdin:?}"
        );
        assert_eq!(
            fs::read(app.join("snapshots").join("kept.txt")).expect("snapshots dir"),
            SNAPSHOTS_DIR_BYTES,
            "stdin {stdin:?}"
        );
    }
}

struct RestoreMode {
    path: PathBuf,
    mode: u32,
}

impl RestoreMode {
    fn lock_down(path: &Path) -> Self {
        let mode = fs::metadata(path).expect("mode").permissions().mode() & 0o777;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod 000");
        Self {
            path: path.to_path_buf(),
            mode,
        }
    }
}

impl Drop for RestoreMode {
    fn drop(&mut self) {
        let restored = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
        if !std::thread::panicking() {
            restored.expect("restore mode");
        }
    }
}

#[test]
fn unreadable_snapshot_does_not_stop_later_removals() {
    let home = TempDir::new().expect("temp home");
    let app = create_app_dir_in(home.path()).expect("app dir");
    write_file(&app.join("config.toml"), CONFIG_BYTES);
    write_file(&app.join("index.db"), INDEX_BYTES);
    write_file(&app.join("snapshot-a").join("note.txt"), b"note");
    let locked = app.join("snapshot-a").join("sub");
    write_file(&locked.join("msg.txt"), NESTED_BYTES);
    write_file(&app.join("snapshot-b").join("msg.txt"), b"later snapshot");
    let _guard = RestoreMode::lock_down(&locked);

    let ran = run_purge(home.path(), &["--yes"], "");

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(ran.stdout, "");
    let needle = format!("could not remove {}:", locked.display());
    assert!(
        ran.stderr.contains(&needle),
        "stderr {}\nmissing {needle}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains(&format!(
            "could not remove {}:",
            app.join("snapshot-a").display()
        )),
        "stderr {}",
        ran.stderr
    );
    assert!(absent(&app.join("index.db")));
    assert!(absent(&app.join("snapshot-a").join("note.txt")));
    assert!(absent(&app.join("snapshot-b")));
    assert!(fs::symlink_metadata(&locked).expect("locked dir").is_dir());
    assert_eq!(
        fs::read(app.join("config.toml")).expect("config"),
        CONFIG_BYTES
    );
    drop(_guard);
    assert_eq!(
        fs::read(locked.join("msg.txt")).expect("nested message"),
        NESTED_BYTES
    );
}

#[test]
fn held_index_lock_deletes_nothing() {
    let home = TempDir::new().expect("temp home");
    let app = write_store(home.path());
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(app.join("index.lock"))
        .expect("open lock");
    lock.try_lock().expect("hold lock");
    let before = sorted_names(&app);

    let ran = run_purge(home.path(), &["--yes"], "");

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(
        ran.stderr,
        "another sync is running; stop it and run purge again\n"
    );
    assert_eq!(ran.stdout, "");
    assert_eq!(sorted_names(&app), before);
    assert_eq!(fs::read(app.join("index.db")).expect("index"), INDEX_BYTES);
    assert_eq!(fs::read(app.join("index.db.new")).expect("new"), NEW_BYTES);
    assert_eq!(
        fs::read(app.join("audit.jsonl")).expect("audit"),
        AUDIT_BYTES
    );
    assert_eq!(
        fs::read(app.join("snapshot-7-11").join("nested").join("msg.txt")).expect("nested"),
        NESTED_BYTES
    );
    assert_eq!(fs::read(app.join("index.lock")).expect("lock"), LOCK_BYTES);
    drop(lock);
}

#[test]
fn missing_app_dir_with_yes_exits_zero_and_creates_nothing() {
    let home = TempDir::new().expect("temp home");

    let ran = run_purge(home.path(), &["--yes"], "");

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(ran.stdout, "");
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(absent(&app_dir(home.path())));
    assert!(absent(&home.path().join("Library")));
}

#[test]
fn symlinks_inside_the_app_dir_are_unlinked_without_touching_targets() {
    let home = TempDir::new().expect("temp home");
    let app = create_app_dir_in(home.path()).expect("app dir");
    let vault = home.path().join("vault");
    write_file(&vault.join("secret.txt"), INDEX_BYTES);
    write_file(&vault.join("tree").join("nested.txt"), NESTED_BYTES);
    write_file(&app.join("config.toml"), CONFIG_BYTES);
    let config_target = vault.join("real-config.toml");
    write_file(&config_target, b"linked-config");
    fs::remove_file(app.join("config.toml")).expect("replace config");
    symlink(&config_target, app.join("config.toml")).expect("config link");
    symlink(vault.join("secret.txt"), app.join("index.db")).expect("index link");
    symlink(vault.join("tree"), app.join("snapshot-4-4")).expect("snapshot link");
    let snapshot = app.join("snapshot-5-6");
    fs::create_dir(&snapshot).expect("snapshot dir");
    symlink(vault.join("secret.txt"), snapshot.join("link")).expect("inner link");
    write_file(&snapshot.join("local.txt"), b"local");

    let ran = run_purge(home.path(), &["--yes"], "");

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(ran.stdout, "");
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_eq!(
        fs::read(vault.join("secret.txt")).expect("secret"),
        INDEX_BYTES
    );
    assert_eq!(
        fs::read(vault.join("tree").join("nested.txt")).expect("nested"),
        NESTED_BYTES
    );
    assert_eq!(
        fs::read(&config_target).expect("linked config"),
        b"linked-config"
    );
    assert_eq!(
        fs::read_link(app.join("config.toml")).expect("config link"),
        config_target
    );
    assert!(absent(&app.join("index.db")));
    assert!(absent(&app.join("snapshot-4-4")));
    assert!(absent(&snapshot));
    assert_eq!(sorted_names(&app), vec!["config.toml".to_string()]);
    assert_secrets_unprinted(&ran);
}

#[test]
fn app_dir_symlink_is_not_followed() {
    let home = TempDir::new().expect("temp home");
    let vault = home.path().join("vault");
    write_file(&vault.join("config.toml"), CONFIG_BYTES);
    write_file(&vault.join("index.db"), INDEX_BYTES);
    write_file(&vault.join("audit.jsonl"), AUDIT_BYTES);
    fs::create_dir_all(vault.join("snapshot-1-2")).expect("snapshot");
    write_file(&vault.join("snapshot-1-2").join("msg.txt"), NESTED_BYTES);
    let parent = home.path().join("Library").join("Application Support");
    fs::create_dir_all(&parent).expect("support dir");
    let link = parent.join("wa-mcp");
    symlink(&vault, &link).expect("app link");

    let ran = run_purge(home.path(), &["--yes"], "");

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.contains("symlink"), "stderr {}", ran.stderr);
    assert!(
        fs::symlink_metadata(&link)
            .expect("link")
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(&link).expect("link target"), vault);
    assert_eq!(
        fs::read(vault.join("config.toml")).expect("config"),
        CONFIG_BYTES
    );
    assert_eq!(
        fs::read(vault.join("index.db")).expect("index"),
        INDEX_BYTES
    );
    assert_eq!(
        fs::read(vault.join("audit.jsonl")).expect("audit"),
        AUDIT_BYTES
    );
    assert_eq!(
        fs::read(vault.join("snapshot-1-2").join("msg.txt")).expect("nested"),
        NESTED_BYTES
    );
    assert_secrets_unprinted(&ran);
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn component() -> impl Strategy<Value = String> {
    prop::collection::vec(0u8..36u8, 1..16).prop_map(|bytes| {
        bytes
            .into_iter()
            .map(|byte| b"abcdefghijklmnopqrstuvwxyz0123456789"[usize::from(byte)] as char)
            .collect()
    })
}

fn index_suffix() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("-wal".to_string()),
        Just("-shm".to_string()),
        Just(".new".to_string()),
        Just(".new-wal".to_string()),
        Just(".new-shm".to_string()),
        Just("-journal".to_string()),
        component().prop_map(|text| format!(".{text}")),
    ]
}

fn declined_answer() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..40)
        .prop_map(|chars| {
            chars
                .into_iter()
                .filter(|ch| *ch != '\n' && *ch != '\r')
                .collect::<String>()
        })
        .prop_filter("anything but y", |answer| answer != "y")
}

fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..48)
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn any_answer_other_than_y_deletes_nothing(answer in declined_answer()) {
        let home = TempDir::new().expect("temp home");
        let app = write_store(home.path());
        let before = sorted_names(&app);

        let ran = run_purge(home.path(), &[], &format!("{answer}\n"));

        prop_assert_eq!(
            ran.code,
            1,
            "answer {:?}\n{}{}",
            answer,
            ran.stdout,
            ran.stderr
        );
        prop_assert_eq!(ran.stdout, format!("{PROMPT}\n"));
        prop_assert!(ran.stderr.contains("not confirmed"), "{}", ran.stderr);
        prop_assert_eq!(sorted_names(&app), before);
        prop_assert_eq!(fs::read(app.join("index.db")).expect("index"), INDEX_BYTES);
        prop_assert_eq!(fs::read(app.join("index.db.new")).expect("new"), NEW_BYTES);
        prop_assert_eq!(fs::read(app.join("config.toml")).expect("config"), CONFIG_BYTES);
        prop_assert_eq!(
            fs::read(app.join("snapshot-7-11").join("nested").join("msg.txt")).expect("nested"),
            NESTED_BYTES
        );
    }

    #[test]
    fn yes_removes_only_index_files_audit_and_snapshot_directories(
        suffix in index_suffix(),
        pid in any::<u32>(),
        ts in any::<u64>(),
        extra in component(),
        keeper in component(),
        file_tag in component(),
        config_bytes in payload(),
        index_bytes in payload(),
        keeper_bytes in payload(),
        plain_bytes in payload(),
    ) {
        let home = TempDir::new().expect("temp home");
        let app = create_app_dir_in(home.path()).expect("app dir");
        let index_name = format!("index.db{suffix}");
        let snapshot_name = format!("snapshot-{pid}-{ts}");
        let extra_name = format!("snapshot-extra-{extra}");
        let plain_name = format!("snapshot-file-{file_tag}");
        write_file(&app.join("config.toml"), &config_bytes);
        write_file(&app.join(&index_name), &index_bytes);
        write_file(&app.join("index.db-wal"), b"wal");
        write_file(&app.join("index.db-shm"), b"shm");
        write_file(&app.join("index.db.new"), b"new");
        write_file(&app.join("index.db.new-wal"), b"new-wal");
        write_file(&app.join("index.db.new-shm"), b"new-shm");
        write_file(&app.join("index.lock"), b"lock");
        write_file(&app.join("audit.jsonl"), b"audit");
        write_file(&app.join("index.d"), &keeper_bytes);
        write_file(&app.join("notes-wal"), b"notes");
        write_file(&app.join(&keeper), &keeper_bytes);
        write_file(&app.join(&plain_name), &plain_bytes);
        write_file(&app.join("other-dir").join("inside.txt"), b"inside");
        write_file(
            &app.join(&snapshot_name).join("nested").join("msg.txt"),
            INDEX_BYTES,
        );
        fs::create_dir(app.join(&extra_name)).expect("extra snapshot");

        let ran = run_purge(home.path(), &["--yes"], "n\n");

        prop_assert_eq!(ran.code, 0, "{}\n{}", ran.stdout, ran.stderr);
        prop_assert_eq!(&ran.stdout, "");
        prop_assert!(ran.stderr.is_empty(), "{}", ran.stderr);
        let secret = std::str::from_utf8(INDEX_BYTES).expect("ascii");
        prop_assert!(!ran.stdout.contains(secret));
        prop_assert!(!ran.stderr.contains(secret));
        prop_assert!(absent(&app.join(&index_name)), "{index_name}");
        prop_assert!(absent(&app.join("index.db-wal")));
        prop_assert!(absent(&app.join("index.db-shm")));
        prop_assert!(absent(&app.join("index.db.new")));
        prop_assert!(absent(&app.join("index.db.new-wal")));
        prop_assert!(absent(&app.join("index.db.new-shm")));
        prop_assert!(absent(&app.join("index.lock")));
        prop_assert!(absent(&app.join("audit.jsonl")));
        prop_assert!(absent(&app.join(&snapshot_name)), "{snapshot_name}");
        prop_assert!(absent(&app.join(&extra_name)), "{extra_name}");
        let mut expected = vec![
            "config.toml".to_string(),
            "index.d".to_string(),
            "notes-wal".to_string(),
            keeper.clone(),
            plain_name.clone(),
            "other-dir".to_string(),
        ];
        expected.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        expected.dedup();
        prop_assert_eq!(sorted_names(&app), expected);
        prop_assert_eq!(fs::read(app.join("config.toml")).expect("config"), config_bytes);
        prop_assert_eq!(fs::read(app.join("index.d")).expect("index.d"), keeper_bytes);
        prop_assert_eq!(fs::read(app.join(&keeper)).expect("keeper"), fs::read(app.join("index.d")).expect("index.d"));
        prop_assert_eq!(fs::read(app.join(&plain_name)).expect("plain"), plain_bytes);
        prop_assert_eq!(
            fs::read(app.join("other-dir").join("inside.txt")).expect("inside"),
            b"inside"
        );
    }
}
