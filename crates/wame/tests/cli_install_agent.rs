//! `wame install --launch-agent`.
//!
//! Every run sets `HOME` and `PATH` on the child. Nothing here reads a real
//! LaunchAgents directory or invokes the real `launchctl` binary.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use assert_cmd::Command;
use plist::Value;
use proptest::prelude::*;
use serde_json::Value as JsonValue;
use tempfile::TempDir;

const NOTICE: &str = "Message text that Claude reads through this tool is sent to \
the model provider as part of your conversation. Excluded chats are never sent.";

const PROMPT: &str = "Continue? [y/N]";

const LABEL: &str = "dev.wame.sync";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_install(
    home: &Path,
    args: &[&str],
    stdin: &str,
    path_dir: &Path,
    launchctl_log: &Path,
    claude_log: &Path,
    invoke_launchctl: bool,
) -> Ran {
    run_at(
        &assert_cmd::cargo::cargo_bin("wame"),
        home,
        args,
        stdin,
        path_dir,
        launchctl_log,
        claude_log,
        invoke_launchctl,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_at(
    exe: &Path,
    home: &Path,
    args: &[&str],
    stdin: &str,
    path_dir: &Path,
    launchctl_log: &Path,
    claude_log: &Path,
    invoke_launchctl: bool,
) -> Ran {
    let mut cmd = Command::new(exe);
    cmd.arg("install");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.env("PATH", path_dir);
    cmd.env("LAUNCHCTL_LOG", launchctl_log);
    cmd.env("CLAUDE_LOG", claude_log);
    if invoke_launchctl {
        cmd.env_remove("WAME_TEST");
    } else {
        cmd.env("WAME_TEST", "1");
    }
    cmd.write_stdin(stdin);
    let asserted = cmd.assert();
    let output = asserted.get_output();
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn prepare(home: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    (bin, home.join("launchctl.log"), home.join("claude.log"))
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("script");
    let mut permissions = fs::metadata(path).expect("script metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod script");
}

fn write_fake_launchctl(bin: &Path, bootout: i32, bootstrap: i32) {
    write_executable(
        &bin.join("launchctl"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$LAUNCHCTL_LOG\"\ncase \"$1\" in\nbootout) exit {bootout} ;;\nbootstrap) exit {bootstrap} ;;\nesac\nexit 99\n"
        ),
    );
}

fn write_fake_claude(bin: &Path) {
    write_executable(
        &bin.join("claude"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CLAUDE_LOG\"\nexit 0\n",
    );
}

fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents/dev.wame.sync.plist")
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

fn wame_exe() -> PathBuf {
    fs::canonicalize(assert_cmd::cargo::cargo_bin("wame")).expect("canonicalize wame")
}

fn copy_wame(dest: &Path) {
    fs::create_dir_all(dest.parent().expect("exe parent")).expect("exe parent");
    fs::copy(wame_exe(), dest).expect("copy wame");
    let mut permissions = fs::metadata(dest).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(dest, permissions).expect("chmod wame");
}

fn utf8_path(path: &Path) -> String {
    path.to_str().expect("utf-8 path").to_string()
}

fn plist_dictionary(path: &Path) -> plist::Dictionary {
    let value = Value::from_file(path).expect("plist");
    value
        .into_dictionary()
        .unwrap_or_else(|| panic!("plist root is not a dictionary"))
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        panic!("expected a string array, got {value:?}");
    };
    items
        .iter()
        .map(|item| {
            item.as_string()
                .unwrap_or_else(|| panic!("expected a string, got {item:?}"))
                .to_string()
        })
        .collect()
}

fn whatsapp_command(home: &Path) -> String {
    let path = home
        .join("Library")
        .join("Application Support")
        .join("Claude")
        .join("claude_desktop_config.json");
    let text = fs::read_to_string(&path).expect("desktop config");
    let value: JsonValue = serde_json::from_str(&text).expect("desktop json");
    value
        .get("mcpServers")
        .and_then(|servers| servers.get("whatsapp"))
        .and_then(|entry| entry.get("command"))
        .and_then(|command| command.as_str())
        .expect("whatsapp command")
        .to_string()
}

fn assert_plain_sync_plist(path: &Path, exe: &Path) {
    let dict = plist_dictionary(path);
    let mut keys: Vec<&str> = dict.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(keys, ["Label", "ProgramArguments", "StartInterval"]);
    assert_eq!(dict.get("Label").and_then(Value::as_string), Some(LABEL));
    assert_eq!(
        string_array(dict.get("ProgramArguments")),
        [utf8_path(exe), "sync".to_string()]
    );
    let interval = dict.get("StartInterval").expect("StartInterval");
    assert_eq!(interval.as_signed_integer(), Some(900));
}

fn assert_open_sync_plist(path: &Path, app: &Path) {
    let dict = plist_dictionary(path);
    let mut keys: Vec<&str> = dict.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(keys, ["Label", "ProgramArguments", "StartInterval"]);
    assert_eq!(dict.get("Label").and_then(Value::as_string), Some(LABEL));
    assert_eq!(
        string_array(dict.get("ProgramArguments")),
        [
            "/usr/bin/open".to_string(),
            "-n".to_string(),
            "-g".to_string(),
            utf8_path(app),
            "--args".to_string(),
            "--sync-once".to_string(),
        ]
    );
    let interval = dict.get("StartInterval").expect("StartInterval");
    assert_eq!(interval.as_signed_integer(), Some(900));
}

fn install_copied(relative: &str) -> (TempDir, TempDir, PathBuf) {
    let root = TempDir::new().expect("exe root");
    let placed = root.path().join(relative);
    copy_wame(&placed);
    let canonical = fs::canonicalize(&placed).expect("canonicalize exe");
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);
    let ran = run_at(
        &placed,
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );
    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_eq!(whatsapp_command(home.path()), utf8_path(&canonical));
    assert!(
        !launchctl_log.exists(),
        "launchctl was invoked under WAME_TEST"
    );
    (root, home, canonical)
}

fn current_uid() -> u32 {
    let output = StdCommand::new("/usr/bin/id")
        .arg("-u")
        .output()
        .expect("id -u");
    assert!(output.status.success(), "id -u: {output:?}");
    let text = String::from_utf8(output.stdout).expect("uid utf-8");
    text.trim().parse().expect("uid is a number")
}

fn sync_agent_error(path: &Path) -> Result<(), String> {
    let value = Value::from_file(path).map_err(|err| err.to_string())?;
    let Some(dict) = value.as_dictionary() else {
        return Err("plist root is not a dictionary".to_string());
    };
    let mut keys: Vec<&str> = dict.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    if keys != ["Label", "ProgramArguments", "StartInterval"] {
        return Err(format!("keys {keys:?}"));
    }
    if dict.get("Label").and_then(Value::as_string) != Some(LABEL) {
        return Err(format!("label {:?}", dict.get("Label")));
    }
    let Some(arguments) = dict.get("ProgramArguments").and_then(Value::as_array) else {
        return Err("ProgramArguments is not an array".to_string());
    };
    if arguments.len() != 2 {
        return Err(format!("ProgramArguments length {}", arguments.len()));
    }
    let Some(program) = arguments[0].as_string() else {
        return Err("program is not a string".to_string());
    };
    if !Path::new(program).is_absolute() {
        return Err(format!("program is not absolute: {program}"));
    }
    let got = fs::canonicalize(program).map_err(|err| err.to_string())?;
    if got != wame_exe() {
        return Err(format!("program {got:?} is not the wame binary"));
    }
    if arguments[1].as_string() != Some("sync") {
        return Err(format!("second argument {:?}", arguments[1]));
    }
    let Some(interval) = dict.get("StartInterval") else {
        return Err("StartInterval is missing".to_string());
    };
    if interval.as_signed_integer() != Some(900) || interval.as_unsigned_integer() != Some(900) {
        return Err(format!("StartInterval {interval:?}"));
    }
    Ok(())
}

fn assert_bootstrap_recorded(log: &Path, plist: &Path) {
    let text = fs::read_to_string(log).expect("launchctl log");
    let args: Vec<&str> = text.lines().collect();
    let uid = current_uid();
    let bootout = format!("gui/{uid}/{LABEL}");
    let domain = format!("gui/{uid}");
    let plist_arg = plist.to_str().expect("utf-8 plist path");
    assert_eq!(
        args,
        [
            "bootout",
            bootout.as_str(),
            "bootstrap",
            domain.as_str(),
            plist_arg,
        ],
        "{text}"
    );
    assert!(
        Path::new(args[4]).is_absolute(),
        "plist path passed to launchctl is not absolute: {}",
        args[4]
    );
}

#[test]
fn written_plist_runs_plain_sync_every_900_seconds() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);
    let plist = launch_agent_path(home.path());

    let ran = run_install(
        home.path(),
        &[
            "--yes",
            "--launch-agent",
            "--claude-desktop",
            "--claude-code",
        ],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
    assert!(
        !ran.stdout.contains(PROMPT),
        "--yes must not ask\n{}",
        ran.stdout
    );
    let desktop = stdout_line(&ran.stdout, "Claude Desktop");
    let code = stdout_line(&ran.stdout, "Ran claude mcp add");
    let wrote = stdout_line(&ran.stdout, "Wrote launch agent");
    let restart = stdout_line(&ran.stdout, "Claude must be restarted.");
    assert!(
        desktop < wrote,
        "desktop {} wrote {}\n{}",
        desktop,
        wrote,
        ran.stdout
    );
    assert!(
        code < wrote,
        "code {} wrote {}\n{}",
        code,
        wrote,
        ran.stdout
    );
    assert!(
        wrote < restart,
        "wrote {} restart {}\n{}",
        wrote,
        restart,
        ran.stdout
    );
    assert!(
        ran.stdout
            .contains("Skipped launchctl (WAME_TEST is set); the agent is not loaded."),
        "{}",
        ran.stdout
    );
    assert!(!launchctl_log.exists(), "launchctl was invoked");
    assert_eq!(mode_bits(&plist), 0o600);
    sync_agent_error(&plist).expect("agent plist");
    assert!(
        sorted_names(plist.parent().expect("LaunchAgents"))
            .iter()
            .all(|name| !name.ends_with(".tmp")),
        "temp file left behind"
    );
}

#[test]
fn confirming_with_y_writes_the_same_agent() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);

    let ran = run_install(
        home.path(),
        &["--launch-agent", "--claude-desktop"],
        "y\n",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
    sync_agent_error(&launch_agent_path(home.path())).expect("agent plist");
    assert!(!launchctl_log.exists());
}

#[test]
fn launchctl_bootstrap_uses_gui_uid_and_the_plist_path() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 0, 0);
    write_fake_claude(&bin);
    let plist = launch_agent_path(home.path());

    let ran = run_install(
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        true,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_bootstrap_recorded(&launchctl_log, &plist);
    assert!(
        ran.stdout.contains(&format!(
            "Loaded launch agent with launchctl bootstrap gui/{} {}",
            current_uid(),
            plist.display()
        )),
        "{}",
        ran.stdout
    );
    sync_agent_error(&plist).expect("agent plist");
}

#[test]
fn bootout_failure_is_ignored_when_bootstrap_succeeds() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 5, 0);
    write_fake_claude(&bin);
    let plist = launch_agent_path(home.path());

    let ran = run_install(
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        true,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_bootstrap_recorded(&launchctl_log, &plist);
    assert!(
        ran.stdout.contains(&format!(
            "Loaded launch agent with launchctl bootstrap gui/{} {}",
            current_uid(),
            plist.display()
        )),
        "{}",
        ran.stdout
    );
}

#[test]
fn launchctl_failure_keeps_the_plist_and_reports_the_status() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 0, 7);
    write_fake_claude(&bin);
    let plist = launch_agent_path(home.path());

    let ran = run_install(
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        true,
    );

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(
        ran.stderr.contains("launchctl"),
        "stderr should name launchctl: {}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains('7'),
        "stderr should name the status: {}",
        ran.stderr
    );
    assert!(
        ran.stdout
            .contains(&format!("Wrote launch agent {}", plist.display())),
        "{}",
        ran.stdout
    );
    assert!(
        !ran.stdout.contains("Loaded launch agent"),
        "a failed load must not be reported as loaded\n{}",
        ran.stdout
    );
    assert_bootstrap_recorded(&launchctl_log, &plist);
    sync_agent_error(&plist).expect("plist remains after a failed load");
}

#[test]
fn symlinked_plist_keeps_the_link_and_its_mode() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 0, 0);
    write_fake_claude(&bin);
    let real_dir = home.path().join("real-agents");
    fs::create_dir_all(&real_dir).expect("real dir");
    let real = real_dir.join("dev.wame.sync.plist");
    fs::write(&real, b"old agent").expect("old plist");
    let mut permissions = fs::metadata(&real).expect("metadata").permissions();
    permissions.set_mode(0o640);
    fs::set_permissions(&real, permissions).expect("chmod");
    let plist = launch_agent_path(home.path());
    fs::create_dir_all(plist.parent().expect("LaunchAgents")).expect("LaunchAgents");
    std::os::unix::fs::symlink(&real, &plist).expect("symlink");
    let inode_before = fs::metadata(&real).expect("inode").ino();

    let ran = run_install(
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        true,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    let link = fs::symlink_metadata(&plist).expect("symlink metadata");
    assert!(link.file_type().is_symlink(), "plist path was replaced");
    assert_eq!(fs::read_link(&plist).expect("readlink"), real);
    assert_ne!(
        fs::metadata(&real).expect("new inode").ino(),
        inode_before,
        "target was truncated in place"
    );
    assert_eq!(mode_bits(&real), 0o640);
    sync_agent_error(&plist).expect("agent plist");
    assert_bootstrap_recorded(&launchctl_log, &plist);
    assert!(
        sorted_names(&real_dir)
            .iter()
            .all(|name| !name.ends_with(".tmp")),
        "temp file left beside the target"
    );
    assert!(
        sorted_names(plist.parent().expect("LaunchAgents"))
            .iter()
            .all(|name| !name.ends_with(".tmp")),
        "temp file left beside the link"
    );
}

#[test]
fn declining_does_not_create_a_launch_agent() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);

    let ran = run_install(
        home.path(),
        &["--launch-agent"],
        "n\n",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );

    assert_eq!(ran.code, 1, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
    assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
    assert!(!home.path().join("Library/LaunchAgents").exists());
    assert!(
        !home
            .path()
            .join("Library/Application Support/wame")
            .exists()
    );
    assert!(!launchctl_log.exists());
    assert!(!claude_log.exists());
}

#[test]
fn install_without_launch_agent_does_not_write_a_plist() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);

    let ran = run_install(
        home.path(),
        &["--yes", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        true,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(!home.path().join("Library/LaunchAgents").exists());
    assert!(!launchctl_log.exists());
}

#[test]
fn dev_build_program_arguments_are_canonical_exe_and_sync() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    write_fake_claude(&bin);
    let exe = wame_exe();

    let ran = run_at(
        &exe,
        home.path(),
        &["--yes", "--launch-agent", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_plain_sync_plist(&launch_agent_path(home.path()), &exe);
    assert_eq!(whatsapp_command(home.path()), utf8_path(&exe));
}

#[test]
fn app_bundle_program_arguments_open_the_app_for_sync_once() {
    let (root, home, canonical) = install_copied("Wame.app/Contents/MacOS/wame");
    let app = canonical
        .parent()
        .expect("MacOS")
        .parent()
        .expect("Contents")
        .parent()
        .expect("app")
        .to_path_buf();
    assert_eq!(
        app.file_name().and_then(|name| name.to_str()),
        Some("Wame.app")
    );
    assert_open_sync_plist(&launch_agent_path(home.path()), &app);
    drop(root);
}

#[test]
fn symlink_install_writes_the_canonical_executable_path() {
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log, claude_log) = prepare(home.path());
    write_fake_launchctl(&bin, 0, 0);
    write_fake_claude(&bin);
    let canonical = wame_exe();
    let canonical_text = utf8_path(&canonical);
    let link = home.path().join("link-wame");
    symlink(&canonical, &link).expect("symlink");
    assert_ne!(utf8_path(&link), canonical_text);

    let ran = run_at(
        &link,
        home.path(),
        &[
            "--yes",
            "--launch-agent",
            "--claude-desktop",
            "--claude-code",
        ],
        "",
        &bin,
        &launchctl_log,
        &claude_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_plain_sync_plist(&launch_agent_path(home.path()), &canonical);
    assert_eq!(whatsapp_command(home.path()), canonical_text);
    let logged = fs::read_to_string(&claude_log).expect("claude log");
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(
        lines,
        [
            "mcp",
            "add",
            "whatsapp",
            "--",
            canonical_text.as_str(),
            "serve",
        ]
    );
}

#[test]
fn app_bundle_of_rejects_a_path_with_no_app() {
    for relative in ["opt/wame", "Tool.app.bak/Contents/MacOS/wame"] {
        let (root, home, canonical) = install_copied(relative);
        assert_plain_sync_plist(&launch_agent_path(home.path()), &canonical);
        drop(root);
    }
}

#[test]
fn app_bundle_of_rejects_an_app_not_followed_by_contents_macos() {
    for relative in [
        "Wame.app/wame",
        "Wame.app/Contents/wame",
        "Wame.app/MacOS/wame",
        "Wame.app/Contents/MacOS/sub/wame",
    ] {
        let (root, home, canonical) = install_copied(relative);
        assert_plain_sync_plist(&launch_agent_path(home.path()), &canonical);
        drop(root);
    }
}

fn stdout_line(stdout: &str, needle: &str) -> usize {
    stdout
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("missing {needle:?} in {stdout}"))
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        cases: 24,
        ..ProptestConfig::default()
    }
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

fn grant_owner_read(path: &Path) {
    let mode = mode_bits(path);
    if mode & 0o400 == 0 {
        let mut permissions = fs::metadata(path).expect("metadata").permissions();
        permissions.set_mode(mode | 0o400);
        fs::set_permissions(path, permissions).expect("chmod u+r");
    }
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn any_previous_plist_becomes_a_900_second_sync_agent(
        previous in prop::collection::vec(any::<u8>(), 0..256),
        mode in 0u32..=0o777,
        desktop in any::<bool>(),
        code in any::<bool>(),
    ) {
        let home = TempDir::new().expect("temp home");
        let (bin, launchctl_log, claude_log) = prepare(home.path());
        write_fake_launchctl(&bin, 9, 9);
        write_fake_claude(&bin);
        let plist = launch_agent_path(home.path());
        fs::create_dir_all(plist.parent().expect("LaunchAgents")).expect("LaunchAgents");
        fs::write(&plist, &previous).expect("previous plist");
        let mut permissions = fs::metadata(&plist).expect("metadata").permissions();
        permissions.set_mode(mode);
        fs::set_permissions(&plist, permissions).expect("chmod previous");
        let mut args = vec!["--yes", "--launch-agent"];
        if desktop {
            args.push("--claude-desktop");
        }
        if code {
            args.push("--claude-code");
        }

        let ran = run_install(
            home.path(),
            &args,
            "",
            &bin,
            &launchctl_log,
            &claude_log,
            false,
        );

        prop_assert_eq!(ran.code, 0, "{}\n{}", ran.stdout, ran.stderr);
        prop_assert!(ran.stderr.is_empty(), "{}", ran.stderr);
        prop_assert_eq!(mode_bits(&plist), mode, "mode was not kept");
        prop_assert!(!launchctl_log.exists(), "launchctl was invoked under WAME_TEST");
        prop_assert!(
            sorted_names(plist.parent().expect("LaunchAgents"))
                .iter()
                .all(|name| !name.ends_with(".tmp")),
            "temp file left behind"
        );
        grant_owner_read(&plist);
        if let Err(err) = sync_agent_error(&plist) {
            return Err(TestCaseError::fail(err));
        }
    }

    #[test]
    fn any_answer_other_than_y_leaves_an_existing_plist_unchanged(answer in declined_answer()) {
        let home = TempDir::new().expect("temp home");
        let (bin, launchctl_log, claude_log) = prepare(home.path());
        write_fake_launchctl(&bin, 9, 9);
        write_fake_claude(&bin);
        let plist = launch_agent_path(home.path());
        fs::create_dir_all(plist.parent().expect("LaunchAgents")).expect("LaunchAgents");
        let original = b"leave-this-plist-alone\n";
        fs::write(&plist, original).expect("existing plist");

        let ran = run_install(
            home.path(),
            &["--launch-agent", "--claude-desktop", "--claude-code"],
            &format!("{answer}\n"),
            &bin,
            &launchctl_log,
            &claude_log,
            false,
        );

        prop_assert_eq!(
            ran.code,
            1,
            "answer {:?}\n{}\n{}",
            answer,
            ran.stdout,
            ran.stderr
        );
        prop_assert!(ran.stdout.contains(NOTICE), "{}", ran.stdout);
        prop_assert!(ran.stdout.contains(PROMPT), "{}", ran.stdout);
        prop_assert_eq!(fs::read(&plist).expect("plist bytes"), original);
        prop_assert!(!launchctl_log.exists());
        prop_assert!(!claude_log.exists());
    }
}
