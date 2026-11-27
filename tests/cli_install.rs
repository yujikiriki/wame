//! `wa-mcp install` without `--launch-agent`.
//!
//! Every run sets `HOME` and `PATH` on the child. Nothing here reads the real
//! home directory or invokes the real `claude` binary.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use proptest::prelude::*;
use serde_json::{Map, Value};
use tempfile::TempDir;
use wa_mcp::cli::config::{Config, ScopeMode};

const NOTICE: &str = "Message text that Claude reads through this tool is sent to \
the model provider as part of your conversation. Excluded chats are never sent.";

const PROMPT: &str = "Continue? [y/N]";

const RESTART: &str = "Claude must be restarted.";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_install(home: &Path, args: &[&str], stdin: &str, path_dir: &Path, claude_log: &Path) -> Ran {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.arg("install");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.env("PATH", path_dir);
    cmd.env("CLAUDE_LOG", claude_log);
    cmd.write_stdin(stdin);
    let asserted = cmd.assert();
    let output = asserted.get_output();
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

fn write_fake_claude(bin: &Path) {
    write_fake_claude_exit(bin, 0);
}

fn write_fake_claude_exit(bin: &Path, code: i32) {
    let script = bin.join("claude");
    fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CLAUDE_LOG\"\nexit {code}\n"),
    )
    .expect("fake claude");
    let mut permissions = fs::metadata(&script)
        .expect("script metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod fake claude");
}

fn app_dir(home: &Path) -> PathBuf {
    home.join("Library/Application Support/wa-mcp")
}

fn config_path(home: &Path) -> PathBuf {
    app_dir(home).join("config.toml")
}

fn desktop_path(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Claude/claude_desktop_config.json")
}

fn write_desktop(home: &Path, bytes: &[u8]) -> PathBuf {
    let path = desktop_path(home);
    fs::create_dir_all(path.parent().expect("claude dir")).expect("claude dir");
    fs::write(&path, bytes).expect("desktop config");
    path
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        names.push(entry.file_name().to_string_lossy().into_owned());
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

fn wa_mcp_exe() -> PathBuf {
    fs::canonicalize(assert_cmd::cargo::cargo_bin("wa-mcp")).expect("canonicalize wa-mcp")
}

fn assert_server_command(command: &str) {
    assert!(
        Path::new(command).is_absolute(),
        "command is not absolute: {command}"
    );
    let got = fs::canonicalize(command).expect("canonicalize command");
    assert_eq!(got, wa_mcp_exe());
}

fn assert_default_config(home: &Path) {
    let path = config_path(home);
    assert_eq!(mode_bits(&app_dir(home)), 0o700);
    assert_eq!(mode_bits(&path), 0o600);
    let text = fs::read_to_string(&path).expect("read config");
    let config = Config::from_toml(&text).expect("parse config");
    assert_eq!(config.source.path, None);
    assert_eq!(config.index.stale_after_minutes, 10);
    assert_eq!(config.index.reply_window_days, 14);
    assert_eq!(config.scope.mode, ScopeMode::All);
    assert!(config.scope.exclude_chats.is_empty());
    assert!(config.scope.exclude_contacts.is_empty());
    assert!(config.scope.allow_chats.is_empty());
    assert_eq!(config.limits.max_messages_per_call, 200);
    assert_eq!(config.limits.max_chars_per_call, 40_000);
    assert_eq!(config.stats.starter_gap_hours, 6);
    assert!(config.audit.enabled);
    assert!(!config.audit.hash_queries);
}

fn printed_claude_command(stdout: &str) -> &str {
    stdout
        .lines()
        .find(|line| line.starts_with("claude mcp add whatsapp -- "))
        .expect("printed claude command")
}

fn command_path_from_printed_line(line: &str) -> String {
    let word = line
        .trim_start_matches("claude mcp add whatsapp -- ")
        .strip_suffix(" serve")
        .expect("printed command shape");
    unquote_shell_word(word)
}

/// Inverse of a pasteable Bourne word: bare text, or single quotes with `'`
/// written as `'\''`.
fn unquote_shell_word(word: &str) -> String {
    if !word.starts_with('\'') {
        return word.to_string();
    }
    let bytes = word.as_bytes();
    let mut out = String::new();
    let mut index = 1;
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            if index + 1 == bytes.len() {
                return out;
            }
            if index + 4 <= bytes.len() && &bytes[index..index + 4] == b"'\\''" {
                out.push('\'');
                index += 4;
                continue;
            }
            panic!("bad shell quote in {word}");
        }
        let ch = word[index..].chars().next().expect("utf-8");
        out.push(ch);
        index += ch.len_utf8();
    }
    panic!("unclosed shell quote in {word}");
}

fn bare_shell_word(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '/' | '.' | '_' | '-' | '+' | ':' | '@' | ',' | '%')
        })
}

/// A Claude Desktop file install is allowed to rewrite: a JSON object whose
/// `mcpServers` member is either absent or a JSON object.
fn desktop_json_is_mergeable(bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let Some(root) = value.as_object() else {
        return false;
    };
    match root.get("mcpServers") {
        None => true,
        Some(servers) => servers.is_object(),
    }
}

fn other_entries_kept(original: &Value, updated: &Value) -> Result<(), String> {
    let Some(original_root) = original.as_object() else {
        return Err("original desktop config is not a JSON object".to_string());
    };
    let Some(updated_root) = updated.as_object() else {
        return Err("updated desktop config is not a JSON object".to_string());
    };
    for (key, value) in original_root {
        if key == "mcpServers" {
            let Some(original_servers) = value.as_object() else {
                return Err("original mcpServers is not a JSON object".to_string());
            };
            let Some(updated_servers) = updated_root.get("mcpServers").and_then(Value::as_object)
            else {
                return Err("mcpServers missing after install".to_string());
            };
            for (name, server) in original_servers {
                if name == "whatsapp" {
                    continue;
                }
                if updated_servers.get(name) != Some(server) {
                    return Err(format!("server {name} was not kept"));
                }
            }
            for name in updated_servers.keys() {
                if name != "whatsapp" && !original_servers.contains_key(name) {
                    return Err(format!("unexpected server {name}"));
                }
            }
        } else if updated_root.get(key) != Some(value) {
            return Err(format!("top-level key {key} was not kept"));
        }
    }
    for key in updated_root.keys() {
        if key != "mcpServers" && !original_root.contains_key(key) {
            return Err(format!("unexpected top-level key {key}"));
        }
    }
    let Some(whatsapp) = updated_root
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.get("whatsapp"))
        .and_then(Value::as_object)
    else {
        return Err("whatsapp server entry is missing".to_string());
    };
    let mut keys: Vec<&str> = whatsapp.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    if keys != ["args", "command"] {
        return Err(format!("whatsapp keys {keys:?}"));
    }
    if whatsapp.get("args") != Some(&serde_json::json!(["serve"])) {
        return Err(format!("whatsapp args {:?}", whatsapp.get("args")));
    }
    let Some(command) = whatsapp.get("command").and_then(Value::as_str) else {
        return Err("whatsapp command is not a string".to_string());
    };
    if !Path::new(command).is_absolute() {
        return Err(format!("command is not absolute: {command}"));
    }
    let got = fs::canonicalize(command).map_err(|err| err.to_string())?;
    let expected = wa_mcp_exe();
    if got != expected {
        return Err(format!("command {got:?} is not {expected:?}"));
    }
    Ok(())
}

#[test]
fn declining_the_notice_changes_nothing() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude(&bin);
    let original = br#"{"mcpServers":{"filesystem":{"command":"fs","args":["/tmp"]}}}"#;
    let desktop = write_desktop(home.path(), original);

    let ran = run_install(home.path(), &[], "n\n", &bin, &log);

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
    assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
    assert!(!app_dir(home.path()).exists());
    assert_eq!(fs::read(&desktop).expect("desktop bytes"), original);
    assert!(backup_names(&sorted_names(desktop.parent().expect("dir"))).is_empty());
    assert!(
        !log.exists(),
        "claude must not run when the notice is declined"
    );
}

#[test]
fn confirming_with_y_installs() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());

    let ran = run_install(home.path(), &["--claude-desktop"], "y\n", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
    assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
    assert!(ran.stdout.contains(RESTART), "{}", ran.stdout);
    assert_default_config(home.path());
    let desktop: Value =
        serde_json::from_slice(&fs::read(desktop_path(home.path())).expect("desktop")).unwrap();
    other_entries_kept(&serde_json::json!({}), &desktop).expect("fresh desktop entry");
    assert!(!log.exists());
}

#[test]
fn yes_installs_both_targets_and_prints_the_claude_code_command() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());

    let ran = run_install(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
    assert!(
        !ran.stdout.contains(PROMPT),
        " --yes must not ask\n{}",
        ran.stdout
    );
    assert!(ran.stdout.contains(RESTART), "{}", ran.stdout);
    assert_default_config(home.path());
    let line = printed_claude_command(&ran.stdout);
    assert_server_command(&command_path_from_printed_line(line));
    let desktop: Value =
        serde_json::from_slice(&fs::read(desktop_path(home.path())).expect("desktop")).unwrap();
    other_entries_kept(&serde_json::json!({}), &desktop).expect("desktop entry");
    assert_eq!(
        sorted_names(desktop_path(home.path()).parent().expect("dir")).len(),
        1
    );
    assert!(!log.exists());
}

#[test]
fn existing_config_file_is_left_byte_for_byte() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let path = config_path(home.path());
    fs::create_dir_all(path.parent().expect("app dir")).expect("app dir");
    let original = b"# keep-me\nanswer = 1\n";
    fs::write(&path, original).expect("config");
    let mut permissions = fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(&path, permissions).expect("chmod config");

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(fs::read(&path).expect("config bytes"), original);
    assert_eq!(mode_bits(&path), 0o644);
    assert_eq!(mode_bits(&app_dir(home.path())), 0o700);
}

#[test]
fn desktop_merge_keeps_other_servers_and_writes_a_backup() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let original = br#"{
  "preferences": {"theme": "dark", "zoom": 1},
  "mcpServers": {
    "filesystem": {"command": "fs", "args": ["/tmp"]},
    "whatsapp": {"command": "old", "args": ["nope"]}
  }
}"#;
    let desktop = write_desktop(home.path(), original);

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    let names = sorted_names(desktop.parent().expect("dir"));
    let backups = backup_names(&names);
    assert_eq!(backups.len(), 1, "{names:?}");
    let stamp = backups[0]
        .strip_prefix("claude_desktop_config.json.bak-")
        .expect("backup suffix");
    assert!(!stamp.is_empty() && stamp.chars().all(|ch| ch.is_ascii_digit()));
    let backup = desktop.parent().expect("dir").join(backups[0]);
    assert_eq!(fs::read(&backup).expect("backup bytes"), original);
    let updated: Value = serde_json::from_slice(&fs::read(&desktop).expect("updated")).unwrap();
    let parsed: Value = serde_json::from_slice(original).unwrap();
    other_entries_kept(&parsed, &updated).expect("kept servers");
    assert!(!log.exists());
}

#[test]
fn malformed_desktop_config_is_left_unchanged_and_reported() {
    let samples: [&[u8]; 6] = [
        br#"{"mcpServers":"#,
        br#"[]"#,
        b"null",
        br#"{"mcpServers":[]}"#,
        br#"{"mcpServers":null,"keep":true}"#,
        br#"{"ok":true} trailing"#,
    ];
    for original in samples {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        write_fake_claude(&bin);
        let desktop = write_desktop(home.path(), original);

        let ran = run_install(home.path(), &["--yes"], "", &bin, &log);

        assert_eq!(
            ran.code, 1,
            "bytes {original:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert!(
            ran.stderr.contains("Fix"),
            "expected a fix in stderr for {original:?}: {}",
            ran.stderr
        );
        assert_eq!(fs::read(&desktop).expect("desktop bytes"), original);
        assert!(backup_names(&sorted_names(desktop.parent().expect("dir"))).is_empty());
        assert!(
            !log.exists(),
            "claude must not run after a bad desktop file"
        );
        assert_default_config(home.path());
    }
}

#[test]
fn claude_code_only_runs_claude_and_leaves_desktop_untouched() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude(&bin);
    let original = br#"{"keep":true,"mcpServers":{"filesystem":{"command":"fs"}}}"#;
    let desktop = write_desktop(home.path(), original);

    let ran = run_install(home.path(), &["--yes", "--claude-code"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains(RESTART), "{}", ran.stdout);
    assert_eq!(fs::read(&desktop).expect("desktop bytes"), original);
    assert!(backup_names(&sorted_names(desktop.parent().expect("dir"))).is_empty());
    let argv = fs::read_to_string(&log).expect("claude log");
    let args: Vec<&str> = argv.lines().collect();
    assert_eq!(args.len(), 6, "{argv}");
    assert_eq!(&args[..4], ["mcp", "add", "whatsapp", "--"]);
    assert_server_command(args[4]);
    assert_eq!(args[5], "serve");
    assert_default_config(home.path());
}

#[test]
fn desktop_only_does_not_run_claude() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude(&bin);

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(!log.exists());
    assert!(desktop_path(home.path()).is_file());
    assert!(
        !ran.stdout.contains("claude mcp add"),
        "desktop-only must not print the Claude Code command\n{}",
        ran.stdout
    );
}

#[test]
fn claude_failure_still_reports_the_desktop_backup() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    write_fake_claude_exit(&bin, 3);
    let original = br#"{"mcpServers":{"filesystem":{"command":"fs","args":["/tmp"]}}}"#;
    let desktop = write_desktop(home.path(), original);

    let ran = run_install(home.path(), &["--yes"], "", &bin, &log);

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(
        ran.stderr.contains("claude"),
        "stderr should name claude: {}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("3"),
        "stderr should name the status: {}",
        ran.stderr
    );
    let dir = desktop.parent().expect("dir");
    let names = sorted_names(dir);
    let backups = backup_names(&names);
    assert_eq!(backups.len(), 1, "{backups:?}");
    let backup = dir.join(backups[0]);
    assert!(
        ran.stdout.contains(&backup.display().to_string()),
        "stdout missing backup {}\n{}",
        backup.display(),
        ran.stdout
    );
    assert!(
        ran.stdout.contains(&desktop.display().to_string()),
        "stdout missing updated config {}\n{}",
        desktop.display(),
        ran.stdout
    );
    assert_eq!(fs::read(&backup).expect("backup"), original);
    let updated: Value =
        serde_json::from_slice(&fs::read(&desktop).expect("updated")).expect("updated json");
    other_entries_kept(
        &serde_json::from_slice(original).expect("original json"),
        &updated,
    )
    .expect("desktop merge kept the other server");
}

#[test]
fn backup_and_rewritten_desktop_config_keep_mode_0600() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let original = br#"{"keep":true,"mcpServers":{"filesystem":{"command":"fs"}}}"#;
    let desktop = write_desktop(home.path(), original);
    let mut permissions = fs::metadata(&desktop).expect("metadata").permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&desktop, permissions).expect("chmod 0600");

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    let dir = desktop.parent().expect("dir");
    let names = sorted_names(dir);
    let backups = backup_names(&names);
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(mode_bits(&dir.join(backups[0])), 0o600);
    assert_eq!(mode_bits(&desktop), 0o600);
    assert_eq!(fs::read(dir.join(backups[0])).expect("backup"), original);
}

#[test]
fn symlinked_desktop_config_stays_a_symlink() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let real_dir = home.path().join("real-claude");
    fs::create_dir_all(&real_dir).expect("real dir");
    let real = real_dir.join("claude_desktop_config.json");
    let original =
        br#"{"preferences":{"theme":"dark"},"mcpServers":{"filesystem":{"command":"fs"}}}"#;
    fs::write(&real, original).expect("real config");
    let desktop = desktop_path(home.path());
    fs::create_dir_all(desktop.parent().expect("claude dir")).expect("claude dir");
    std::os::unix::fs::symlink(&real, &desktop).expect("symlink");
    let inode_before = fs::metadata(&real).expect("inode").ino();

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    let link = fs::symlink_metadata(&desktop).expect("symlink metadata");
    assert!(link.file_type().is_symlink(), "config path was replaced");
    assert_eq!(fs::read_link(&desktop).expect("readlink"), real);
    assert_ne!(
        fs::metadata(&real).expect("new inode").ino(),
        inode_before,
        "target was truncated in place"
    );
    let updated: Value =
        serde_json::from_slice(&fs::read(&real).expect("target bytes")).expect("target json");
    other_entries_kept(
        &serde_json::from_slice(original).expect("original json"),
        &updated,
    )
    .expect("merged target");
    assert!(
        sorted_names(&real_dir)
            .iter()
            .all(|name| !name.ends_with(".tmp")),
        "temp file left beside the target"
    );
}

#[test]
fn second_install_writes_a_second_backup() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let original = br#"{"mcpServers":{"filesystem":{"command":"fs","args":["/tmp"]}}}"#;
    let desktop = write_desktop(home.path(), original);

    let first = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);
    let second = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(
        first.code, 0,
        "stdout {}\nstderr {}",
        first.stdout, first.stderr
    );
    assert_eq!(
        second.code, 0,
        "stdout {}\nstderr {}",
        second.stdout, second.stderr
    );
    let names = sorted_names(desktop.parent().expect("dir"));
    let backups = backup_names(&names);
    assert_eq!(backups.len(), 2, "{backups:?}");
    let updated: Value =
        serde_json::from_slice(&fs::read(&desktop).expect("updated")).expect("updated json");
    let servers = updated["mcpServers"]
        .as_object()
        .expect("mcpServers object");
    assert_eq!(servers.len(), 2, "{servers:?}");
    assert!(servers.contains_key("whatsapp"));
    assert!(servers.contains_key("filesystem"));
    other_entries_kept(
        &serde_json::from_slice(original).expect("original json"),
        &updated,
    )
    .expect("second merge kept the other server");
}

#[test]
fn occupied_backup_name_gets_a_numeric_suffix() {
    let home = TempDir::new().expect("temp home");
    let (bin, log) = prepare(home.path());
    let original = br#"{"keep":1}"#;
    let desktop = write_desktop(home.path(), original);
    let dir = desktop.parent().expect("dir");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    for stamp in now.saturating_sub(1)..=now.saturating_add(5) {
        fs::write(
            dir.join(format!("claude_desktop_config.json.bak-{stamp}")),
            b"occupied\n",
        )
        .expect("occupy backup name");
    }

    let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    let saved: Vec<String> = backup_names(&sorted_names(dir))
        .into_iter()
        .filter(|name| fs::read(dir.join(name)).expect("backup") == original)
        .map(str::to_string)
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    let suffix = saved[0]
        .strip_prefix("claude_desktop_config.json.bak-")
        .expect("backup prefix");
    let (stamp, index) = suffix.split_once('-').expect("numeric suffix");
    assert!(!stamp.is_empty() && stamp.chars().all(|ch| ch.is_ascii_digit()));
    assert!(!index.is_empty() && index.chars().all(|ch| ch.is_ascii_digit()));
    assert!(ran.stdout.contains(&saved[0]), "{}", ran.stdout);
}

#[test]
fn registration_command_single_quotes_shell_special_paths() {
    let plain = wa_mcp::cli::install::claude_registration_command("/usr/local/bin/wa-mcp");
    assert_eq!(
        plain,
        "claude mcp add whatsapp -- /usr/local/bin/wa-mcp serve"
    );
    assert_eq!(
        command_path_from_printed_line(&plain),
        "/usr/local/bin/wa-mcp"
    );

    let spaced = wa_mcp::cli::install::claude_registration_command("/tmp/My Tools/wa-mcp");
    assert_eq!(
        spaced,
        "claude mcp add whatsapp -- '/tmp/My Tools/wa-mcp' serve"
    );
    assert_eq!(
        command_path_from_printed_line(&spaced),
        "/tmp/My Tools/wa-mcp"
    );

    let quoted = wa_mcp::cli::install::claude_registration_command("/tmp/it's/wa-mcp");
    assert_eq!(
        quoted,
        "claude mcp add whatsapp -- '/tmp/it'\\''s/wa-mcp' serve"
    );
    assert_eq!(command_path_from_printed_line(&quoted), "/tmp/it's/wa-mcp");

    let expanded = wa_mcp::cli::install::claude_registration_command("/tmp/$HOME/`id`/wa-mcp");
    assert_eq!(
        expanded,
        "claude mcp add whatsapp -- '/tmp/$HOME/`id`/wa-mcp' serve"
    );
    assert_eq!(
        command_path_from_printed_line(&expanded),
        "/tmp/$HOME/`id`/wa-mcp"
    );
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn json_key() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 1..12)
        .prop_map(|chars| chars.into_iter().collect::<String>())
}

fn json_leaf() -> impl Strategy<Value = Value> + 'static {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| Value::Number(number.into())),
        prop::collection::vec(any::<char>(), 0..24)
            .prop_map(|chars| Value::String(chars.into_iter().collect::<String>())),
    ]
}

fn json_value() -> impl Strategy<Value = Value> {
    json_leaf().prop_recursive(2, 16, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::hash_map(json_key(), inner, 0..3)
                .prop_map(|entries| { Value::Object(Map::from_iter(entries)) }),
        ]
    })
}

fn shell_path() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..32).prop_map(|chars| chars.into_iter().collect())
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

fn desktop_document() -> impl Strategy<Value = Vec<u8>> {
    (
        prop::collection::hash_map(
            json_key().prop_filter("not mcpServers", |key| key != "mcpServers"),
            json_value(),
            0..5,
        ),
        any::<bool>(),
        prop::collection::hash_map(
            json_key().prop_filter("not whatsapp", |key| key != "whatsapp"),
            json_value(),
            0..5,
        ),
        any::<bool>(),
    )
        .prop_map(|(top, include_servers, servers, replace_whatsapp)| {
            let mut root = Map::new();
            for (key, value) in top {
                root.insert(key, value);
            }
            if include_servers {
                let mut server_map = Map::from_iter(servers);
                if replace_whatsapp {
                    server_map.insert(
                        "whatsapp".to_string(),
                        serde_json::json!({"command": "old-command", "args": ["nope"]}),
                    );
                }
                root.insert("mcpServers".to_string(), Value::Object(server_map));
            }
            serde_json::to_vec(&Value::Object(root)).expect("serialize desktop json")
        })
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn any_answer_other_than_y_changes_nothing(answer in declined_answer()) {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        write_fake_claude(&bin);
        let original = br#"{"keep":1,"mcpServers":{"filesystem":{"command":"fs"}}}"#;
        let desktop = write_desktop(home.path(), original);

        let ran = run_install(home.path(), &[], &format!("{answer}\n"), &bin, &log);

        prop_assert_eq!(
            ran.code,
            1,
            "answer {:?}\n{}{}",
            answer,
            ran.stdout,
            ran.stderr
        );
        prop_assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
        prop_assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
        prop_assert!(!app_dir(home.path()).exists());
        prop_assert_eq!(fs::read(&desktop).expect("desktop bytes"), original);
        prop_assert!(!log.exists());
    }

    #[test]
    fn any_other_desktop_keys_and_servers_are_kept(original_bytes in desktop_document()) {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        let desktop = write_desktop(home.path(), &original_bytes);
        let original: Value = serde_json::from_slice(&original_bytes).expect("generated object");

        let ran = run_install(home.path(), &["--yes", "--claude-desktop"], "", &bin, &log);

        prop_assert_eq!(ran.code, 0, "{}\n{}", ran.stdout, ran.stderr);
        prop_assert!(ran.stdout.contains(RESTART));
        let updated: Value = serde_json::from_slice(&fs::read(&desktop).expect("updated"))
            .expect("updated json");
        if let Err(err) = other_entries_kept(&original, &updated) {
            return Err(TestCaseError::fail(err));
        }
        let names = sorted_names(desktop.parent().expect("dir"));
        let backups = backup_names(&names);
        prop_assert_eq!(backups.len(), 1, "{:?}", names);
        let stamp = backups[0]
            .strip_prefix("claude_desktop_config.json.bak-")
            .expect("backup suffix");
        prop_assert!(!stamp.is_empty() && stamp.chars().all(|ch| ch.is_ascii_digit()));
        let backup = desktop.parent().expect("dir").join(backups[0]);
        prop_assert_eq!(fs::read(&backup).expect("backup"), original_bytes);
        prop_assert!(!log.exists());
    }

    #[test]
    fn unmergeable_desktop_json_is_left_byte_for_byte(
        original in prop::collection::vec(any::<u8>(), 0..64)
            .prop_filter("unmergeable", |bytes| !desktop_json_is_mergeable(bytes))
    ) {
        let home = TempDir::new().expect("temp home");
        let (bin, log) = prepare(home.path());
        write_fake_claude(&bin);
        let desktop = write_desktop(home.path(), &original);

        let ran = run_install(home.path(), &["--yes"], "", &bin, &log);

        prop_assert_eq!(ran.code, 1, "{}\n{}", ran.stdout, ran.stderr);
        prop_assert!(ran.stderr.contains("Fix"), "{}", ran.stderr);
        prop_assert_eq!(fs::read(&desktop).expect("desktop bytes"), original);
        prop_assert!(backup_names(&sorted_names(desktop.parent().expect("dir"))).is_empty());
        prop_assert!(!log.exists());
        prop_assert!(config_path(home.path()).is_file());
    }

    #[test]
    fn any_path_is_one_pasteable_shell_word(path in shell_path()) {
        let line = wa_mcp::cli::install::claude_registration_command(&path);
        let word = line
            .strip_prefix("claude mcp add whatsapp -- ")
            .and_then(|rest| rest.strip_suffix(" serve"))
            .expect("command shape");
        prop_assert_eq!(&unquote_shell_word(word), &path);
        if bare_shell_word(&path) {
            prop_assert_eq!(word, path.as_str());
        } else {
            prop_assert!(word.starts_with('\''), "{line}");
            prop_assert!(word.ends_with('\''), "{line}");
        }
    }
}
