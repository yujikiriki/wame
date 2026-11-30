//! `wame uninstall [--purge] [--yes]`.
//!
//! Every run sets `HOME` to a temp directory, `PATH` to a temp bin directory,
//! and `WAME_TEST=1`. Nothing here reads a real home, Claude config, LaunchAgents
//! directory, or app bundle, and nothing invokes `launchctl`, `pkill`, or `claude`.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

const PROMPT: &str = "Continue? [y/N]";

const RESTART: &str = "Claude must be restarted.";

const NOTHING: &str = "Claude Desktop: nothing to remove";

const CLAUDE_REMOVE: &str = "claude mcp remove whatsapp";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_uninstall(
    home: &Path,
    args: &[&str],
    stdin: &str,
    path_dir: &Path,
    claude_log: &Path,
) -> Ran {
    let mut cmd = Command::cargo_bin("wame").expect("wame binary");
    cmd.arg("uninstall");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.env("PATH", path_dir);
    cmd.env("WAME_TEST", "1");
    cmd.env("CLAUDE_LOG", claude_log);
    cmd.write_stdin(stdin);
    let output = cmd.assert().get_output().clone();
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn prepare(home: &Path) -> (PathBuf, PathBuf) {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    (bin, home.join("claude.log"))
}

fn write_executable(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("script dir");
    }
    fs::write(path, body).expect("script");
    let mut permissions = fs::metadata(path).expect("script metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod script");
}

fn write_fake_claude(bin: &Path, code: i32) {
    write_executable(
        &bin.join("claude"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$CLAUDE_LOG\"\nexit {code}\n"),
    );
}

fn app_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("wame")
}

fn desktop_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("Claude")
        .join("claude_desktop_config.json")
}

fn launch_agents(home: &Path) -> PathBuf {
    home.join("Library").join("LaunchAgents")
}

fn sync_plist(home: &Path) -> PathBuf {
    launch_agents(home).join("dev.wame.sync.plist")
}

fn tray_plist(home: &Path) -> PathBuf {
    launch_agents(home).join("dev.wame.tray.plist")
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent dir");
    }
    fs::write(path, bytes).expect("write file");
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions).expect("chmod");
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir") {
        names.push(
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn backup_names(names: &[String]) -> Vec<&str> {
    names
        .iter()
        .filter(|name| name.starts_with("claude_desktop_config.json.bak-"))
        .map(String::as_str)
        .collect()
}

fn current_uid() -> u32 {
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    getuid()
}

fn assert_skipped(stdout: &str) {
    let uid = current_uid();
    let expected = [
        format!("skipped (test): launchctl bootout gui/{uid}/dev.wame.sync"),
        format!("skipped (test): launchctl bootout gui/{uid}/dev.wame.tray"),
        format!("skipped (test): /usr/bin/pkill -x wame-tray -U {uid}"),
    ];
    for line in &expected {
        let count = stdout.lines().filter(|got| got == line).count();
        assert_eq!(count, 1, "expected one {line:?}\n{stdout}");
    }
}

fn assert_restart(stdout: &str) {
    assert!(
        stdout.lines().any(|line| line == RESTART),
        "missing restart line\n{stdout}"
    );
}

fn has_prompt(stdout: &str) -> bool {
    stdout.lines().any(|line| line == PROMPT)
}

/// Drop `mcpServers.whatsapp` and keep every other key. Independent of uninstall.
fn without_whatsapp(original: &Value) -> Value {
    let mut value = original.clone();
    let Some(servers) = value.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return value;
    };
    servers.remove("whatsapp");
    value
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).expect("json bytes")).expect("json")
}

fn app_files(app: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    walk(app, app, &mut out);
    out.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    out
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("walk") {
        names.push(entry.expect("entry").file_name());
    }
    names.sort_by(|left, right| left.as_encoded_bytes().cmp(right.as_encoded_bytes()));
    for name in names {
        let path = dir.join(&name);
        let meta = fs::symlink_metadata(&path).expect("metadata");
        let rel = path
            .strip_prefix(root)
            .expect("relative")
            .to_string_lossy()
            .into_owned();
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path).expect("link");
            out.push((rel, target.as_os_str().as_encoded_bytes().to_vec()));
            continue;
        }
        if meta.is_dir() {
            walk(root, &path, out);
            continue;
        }
        out.push((rel, fs::read(&path).expect("file bytes")));
    }
}

fn write_store(home: &Path) -> PathBuf {
    let app = app_dir(home);
    write_file(&app.join("config.toml"), b"timezone = \"UTC\"\n");
    write_file(&app.join("index.db"), b"index-bytes");
    write_file(&app.join("index.lock"), b"lock-bytes");
    write_file(&app.join("audit.jsonl"), b"{\"tool\":\"search\"}\n");
    write_file(&app.join("notes.txt"), b"keep-me-on-plain-uninstall\n");
    write_file(&app.join("snapshot-1-2").join("msg.txt"), b"snapshot-bytes");
    app
}

#[test]
fn refusal_changes_nothing_and_exits_1() {
    let answers = ["n\n", "yes\n", "\n", "Y\n"];
    let original = br#"{"preferences":{"theme":"dark"},"mcpServers":{"whatsapp":{"command":"wame","args":["serve"]},"filesystem":{"command":"fs"}}}"#;
    for answer in answers {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        write_fake_claude(&bin, 0);
        let desktop = desktop_path(home.path());
        write_file(&desktop, original);
        set_mode(&desktop, 0o640);
        write_file(&sync_plist(home.path()), b"sync-agent");
        write_file(&tray_plist(home.path()), b"tray-agent");
        let app = write_store(home.path());
        let before_app = app_files(&app);
        let before_names = sorted_names(desktop.parent().expect("claude dir"));

        let ran = run_uninstall(home.path(), &[], answer, &bin, &log);

        assert_eq!(
            ran.code, 1,
            "answer {answer:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert!(has_prompt(&ran.stdout), "answer {answer:?}\n{}", ran.stdout);
        assert!(
            !ran.stdout.contains("skipped (test):"),
            "refused uninstall must not boot out\n{}",
            ran.stdout
        );
        assert!(
            !ran.stdout.contains(RESTART),
            "refused uninstall must not finish\n{}",
            ran.stdout
        );
        assert_eq!(fs::read(&desktop).expect("desktop"), original);
        assert_eq!(mode_bits(&desktop), 0o640);
        assert_eq!(
            sorted_names(desktop.parent().expect("claude dir")),
            before_names
        );
        assert_eq!(
            fs::read(sync_plist(home.path())).expect("sync"),
            b"sync-agent"
        );
        assert_eq!(
            fs::read(tray_plist(home.path())).expect("tray"),
            b"tray-agent"
        );
        assert_eq!(app_files(&app), before_app);
        assert!(
            !log.exists(),
            "claude must not run when uninstall is refused"
        );
    }
}

#[test]
fn yes_skips_the_prompt_even_if_stdin_declines() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let original = br#"{"mcpServers":{"whatsapp":{"command":"old"}}}"#;
    let desktop = desktop_path(home.path());
    write_file(&desktop, original);

    let ran = run_uninstall(home.path(), &["--yes"], "n\n", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(!has_prompt(&ran.stdout), "{}", ran.stdout);
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
    let updated = read_json(&desktop);
    assert_eq!(updated, without_whatsapp(&read_json_bytes(original)));
    assert!(
        updated
            .get("mcpServers")
            .expect("servers")
            .get("whatsapp")
            .is_none()
    );
}

fn read_json_bytes(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("json bytes")
}

#[test]
fn removes_only_whatsapp_and_writes_a_backup() {
    let samples: [&[u8]; 3] = [
        br#"{"preferences":{"theme":"dark","zoom":1},"mcpServers":{"filesystem":{"command":"fs","args":["/tmp"]},"whatsapp":{"command":"old","args":["serve"]}}}"#,
        br#"{"mcpServers":{"whatsapp":{"command":"only"},"WhatsApp":{"command":"other"}}}"#,
        br#"{"keep":true,"mcpServers":{"whatsapp":null}}"#,
    ];
    for original in samples {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        let desktop = desktop_path(home.path());
        write_file(&desktop, original);
        set_mode(&desktop, 0o640);
        let parsed = read_json_bytes(original);

        let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

        assert_eq!(
            ran.code, 0,
            "bytes {original:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert!(ran.stderr.is_empty(), "{}", ran.stderr);
        assert_restart(&ran.stdout);
        assert_skipped(&ran.stdout);
        let names = sorted_names(desktop.parent().expect("claude dir"));
        let backups = backup_names(&names);
        assert_eq!(backups.len(), 1, "{names:?}");
        let backup = desktop.parent().expect("dir").join(backups[0]);
        assert_eq!(fs::read(&backup).expect("backup"), original);
        assert_eq!(mode_bits(&backup), 0o640);
        assert_eq!(mode_bits(&desktop), 0o640);
        let updated = read_json(&desktop);
        assert_eq!(updated, without_whatsapp(&parsed));
        assert!(updated["mcpServers"].get("whatsapp").is_none());
        assert!(
            ran.stdout.lines().any(|line| line == CLAUDE_REMOVE),
            "claude is absent, so the remove command must be printed\n{}",
            ran.stdout
        );
    }
}

#[test]
fn missing_config_or_key_prints_nothing_to_remove() {
    let samples: [Option<&[u8]>; 3] = [
        None,
        Some(br#"{"preferences":{"theme":"dark"}}"#),
        Some(br#"{"mcpServers":{"filesystem":{"command":"fs"}}}"#),
    ];
    for original in samples {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        if let Some(bytes) = original {
            write_file(&desktop_path(home.path()), bytes);
        }

        let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

        assert_eq!(
            ran.code, 0,
            "original {original:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert!(ran.stderr.is_empty(), "{}", ran.stderr);
        assert!(
            ran.stdout.lines().any(|line| line == NOTHING),
            "{:?}",
            ran.stdout
        );
        assert_restart(&ran.stdout);
        assert_skipped(&ran.stdout);
        match original {
            None => assert!(!desktop_path(home.path()).exists()),
            Some(bytes) => {
                assert_eq!(fs::read(desktop_path(home.path())).expect("desktop"), bytes);
                let desktop = desktop_path(home.path());
                let parent = desktop.parent().expect("dir");
                assert!(backup_names(&sorted_names(parent)).is_empty());
            }
        }
    }
}

#[test]
fn malformed_json_is_untouched_and_uninstall_continues() {
    let samples: [&[u8]; 5] = [
        br#"{"mcpServers":"#,
        br#"[]"#,
        b"null",
        br#"{"mcpServers":["whatsapp"]}"#,
        br#"{"mcpServers":{"whatsapp":{"command":"x"}}} trailing"#,
    ];
    for original in samples {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        write_fake_claude(&bin, 0);
        let desktop = desktop_path(home.path());
        write_file(&desktop, original);
        write_file(&sync_plist(home.path()), b"sync-agent");
        write_file(&tray_plist(home.path()), b"tray-agent");

        let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

        assert_eq!(
            ran.code, 1,
            "bytes {original:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert!(!ran.stderr.is_empty(), "malformed JSON must be reported");
        assert!(
            !ran.stdout.contains(NOTHING),
            "malformed JSON is not an absent key\n{}",
            ran.stdout
        );
        assert_eq!(fs::read(&desktop).expect("desktop"), original);
        assert!(backup_names(&sorted_names(desktop.parent().expect("dir"))).is_empty());
        assert!(
            !sync_plist(home.path()).exists(),
            "sync plist must still be removed"
        );
        assert!(
            !tray_plist(home.path()).exists(),
            "tray plist must still be removed"
        );
        assert_eq!(
            fs::read(&log).expect("claude log"),
            b"mcp\nremove\nwhatsapp\n"
        );
        assert_restart(&ran.stdout);
        assert_skipped(&ran.stdout);
    }
}

#[test]
fn both_plists_are_deleted_and_test_skips_are_printed() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_file(&sync_plist(home.path()), b"sync-agent");
    write_file(&tray_plist(home.path()), b"tray-agent");
    let keeper = launch_agents(home.path()).join("com.example.keep.plist");
    write_file(&keeper, b"keep-agent");
    let plist_target = home.path().join("real-tray.plist");
    write_file(&plist_target, b"real-tray");
    fs::remove_file(tray_plist(home.path())).expect("replace tray");
    symlink(&plist_target, tray_plist(home.path())).expect("tray link");

    let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(!sync_plist(home.path()).exists());
    assert!(!tray_plist(home.path()).exists());
    assert_eq!(fs::read(&keeper).expect("keeper"), b"keep-agent");
    assert_eq!(fs::read(&plist_target).expect("link target"), b"real-tray");
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
    assert!(
        ran.stdout.lines().any(|line| line == CLAUDE_REMOVE),
        "{}",
        ran.stdout
    );
}

#[test]
fn claude_on_path_is_invoked_with_mcp_remove() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude(&bin, 0);

    let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_eq!(
        fs::read(&log).expect("claude log"),
        b"mcp\nremove\nwhatsapp\n"
    );
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
}

#[test]
fn claude_failure_is_reported_and_does_not_stop_removal() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude(&bin, 3);
    let original =
        br#"{"mcpServers":{"whatsapp":{"command":"old"},"filesystem":{"command":"fs"}}}"#;
    let desktop = desktop_path(home.path());
    write_file(&desktop, original);
    write_file(&sync_plist(home.path()), b"sync-agent");

    let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(!ran.stderr.is_empty(), "claude failure must be reported");
    assert_eq!(
        fs::read(&log).expect("claude log"),
        b"mcp\nremove\nwhatsapp\n"
    );
    assert_eq!(
        read_json(&desktop),
        without_whatsapp(&read_json_bytes(original))
    );
    assert!(!sync_plist(home.path()).exists());
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
}

#[test]
fn without_purge_keeps_and_reports_the_app_dir() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let app = write_store(home.path());
    let before = app_files(&app);
    let sibling = home
        .path()
        .join("Library")
        .join("Application Support")
        .join("other.txt");
    write_file(&sibling, b"sibling");

    let ran = run_uninstall(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(
        ran.stdout
            .lines()
            .any(|line| line == format!("Kept: {}", app.display())),
        "{}",
        ran.stdout
    );
    assert!(
        !ran.stdout.contains("Will remove the app dir"),
        "{}",
        ran.stdout
    );
    assert_eq!(app_files(&app), before);
    assert_eq!(fs::read(&sibling).expect("sibling"), b"sibling");
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
}

#[test]
fn purge_removes_the_whole_app_dir() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let app = write_store(home.path());
    let sibling = home
        .path()
        .join("Library")
        .join("Application Support")
        .join("other.txt");
    write_file(&sibling, b"sibling");

    let ran = run_uninstall(home.path(), &["--purge", "--yes"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(fs::symlink_metadata(&app).is_err(), "app dir must be gone");
    assert_eq!(fs::read(&sibling).expect("sibling"), b"sibling");
    assert!(
        !ran.stdout.lines().any(|line| line.starts_with("Kept:")),
        "{}",
        ran.stdout
    );
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
}

#[test]
fn purge_with_the_index_lock_held_leaves_the_app_dir_intact() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let app = write_store(home.path());
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(app.join("index.lock"))
        .expect("open lock");
    lock.try_lock().expect("hold lock");
    let before = app_files(&app);
    let original = br#"{"mcpServers":{"whatsapp":{"command":"old"}}}"#;
    write_file(&desktop_path(home.path()), original);
    write_file(&sync_plist(home.path()), b"sync-agent");

    let ran = run_uninstall(home.path(), &["--purge", "--yes"], "", &bin, &log);

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(
        ran.stderr.contains("another sync is running"),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("run uninstall --purge again")
            && !ran.stderr.contains("run purge again"),
        "{}",
        ran.stderr
    );
    assert_eq!(app_files(&app), before);
    assert_eq!(
        read_json(&desktop_path(home.path())),
        without_whatsapp(&read_json_bytes(original))
    );
    assert!(!sync_plist(home.path()).exists());
    assert!(
        !ran.stdout.lines().any(|line| line.starts_with("Kept:")),
        "{}",
        ran.stdout
    );
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
    drop(lock);
}

#[test]
fn symlinked_app_dir_is_refused() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let vault = home.path().join("vault");
    write_file(&vault.join("config.toml"), b"timezone = \"UTC\"\n");
    write_file(&vault.join("index.db"), b"index-bytes");
    write_file(&vault.join("audit.jsonl"), b"audit");
    write_file(
        &vault.join("snapshot-1-2").join("msg.txt"),
        b"snapshot-bytes",
    );
    let parent = home.path().join("Library").join("Application Support");
    fs::create_dir_all(&parent).expect("support dir");
    let link = parent.join("wame");
    symlink(&vault, &link).expect("app link");
    write_file(&sync_plist(home.path()), b"sync-agent");
    let before = app_files(&vault);

    let ran = run_uninstall(home.path(), &["--purge", "--yes"], "", &bin, &log);

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(
        ran.stderr.contains("app dir is a symlink"),
        "{}",
        ran.stderr
    );
    assert!(
        fs::symlink_metadata(&link)
            .expect("link")
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(&link).expect("target"), vault);
    assert_eq!(app_files(&vault), before);
    assert!(!sync_plist(home.path()).exists(), "earlier steps still run");
    assert_restart(&ran.stdout);
    assert_skipped(&ran.stdout);
}
