//! `wame install --login-item`.
//!
//! Every run sets `HOME` to a temp directory and `WAME_TEST=1`, except the one
//! case that records a fake `launchctl` on `PATH`. Nothing here reads a real
//! LaunchAgents directory or invokes the real `launchctl` binary.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use assert_cmd::Command;
use plist::Value;
use tempfile::TempDir;

const REFUSAL: &str = "--login-item needs wame to run from inside Wame.app";

const LABEL: &str = "dev.wame.tray";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_at(
    exe: &Path,
    home: &Path,
    args: &[&str],
    stdin: &str,
    path_dir: &Path,
    launchctl_log: &Path,
    invoke_launchctl: bool,
) -> Ran {
    let mut cmd = Command::new(exe);
    cmd.arg("install");
    cmd.args(args);
    cmd.env("HOME", home);
    cmd.env("PATH", path_dir);
    cmd.env("LAUNCHCTL_LOG", launchctl_log);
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

fn prepare(home: &Path) -> (PathBuf, PathBuf) {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    (bin, home.join("launchctl.log"))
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

fn tray_plist(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents/dev.wame.tray.plist")
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

fn wame_bin() -> PathBuf {
    fs::canonicalize(assert_cmd::cargo::cargo_bin("wame")).expect("canonicalize wame")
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

fn utf8(path: &Path) -> String {
    path.to_str().expect("utf-8 path").to_string()
}

/// Copy the test binary to `Wame.app/Contents/MacOS/wame` and return the
/// temp root (kept alive by the caller), the path used to exec it, and the
/// canonical `.app` directory.
fn place_app() -> (TempDir, PathBuf, PathBuf) {
    let root = TempDir::new().expect("app root");
    let exe = root.path().join("Wame.app/Contents/MacOS/wame");
    fs::create_dir_all(exe.parent().expect("MacOS")).expect("MacOS");
    fs::copy(wame_bin(), &exe).expect("copy wame");
    let mut permissions = fs::metadata(&exe).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&exe, permissions).expect("chmod wame");
    let canonical = fs::canonicalize(&exe).expect("canonicalize exe");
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
    (root, exe, app)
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

fn assert_login_item_plist(path: &Path, app: &Path) {
    let value = Value::from_file(path).expect("login item plist");
    let Some(dict) = value.as_dictionary() else {
        panic!("plist root is not a dictionary: {value:?}");
    };
    let mut keys: Vec<&str> = dict.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(
        keys,
        [
            "AssociatedBundleIdentifiers",
            "Label",
            "LimitLoadToSessionType",
            "ProgramArguments",
            "RunAtLoad",
        ]
    );
    assert_eq!(dict.get("Label").and_then(Value::as_string), Some(LABEL));
    assert_eq!(
        string_array(dict.get("ProgramArguments")),
        [
            "/usr/bin/open".to_string(),
            "-n".to_string(),
            "-g".to_string(),
            utf8(app),
        ]
    );
    assert_eq!(
        dict.get("RunAtLoad").and_then(Value::as_boolean),
        Some(true)
    );
    assert_eq!(
        dict.get("LimitLoadToSessionType")
            .and_then(Value::as_string),
        Some("Aqua")
    );
    assert_eq!(
        string_array(dict.get("AssociatedBundleIdentifiers")),
        [LABEL.to_string()]
    );
    assert!(dict.get("StartInterval").is_none());
}

fn relative_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .collect::<Result<Vec<_>, _>>()
            .expect("dir entry");
        entries.sort_by(|left, right| {
            left.file_name()
                .as_bytes()
                .cmp(right.file_name().as_bytes())
        });
        for entry in entries {
            let path = entry.path();
            if entry.file_type().expect("file type").is_dir() {
                stack.push(path);
            } else {
                files.push(
                    path.strip_prefix(root)
                        .expect("under root")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    files.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    files
}

#[test]
fn install_help_lists_login_item() {
    let home = TempDir::new().expect("temp home");
    let mut cmd = Command::cargo_bin("wame").expect("wame binary");
    cmd.env("HOME", home.path());
    cmd.env("WAME_TEST", "1");
    cmd.args(["install", "--help"]);
    let asserted = cmd.assert().success();
    let stdout = String::from_utf8(asserted.get_output().stdout.clone()).expect("utf-8 help");
    assert!(
        stdout.contains("--login-item"),
        "install --help missing --login-item\n{stdout}"
    );
}

#[test]
fn login_item_outside_an_app_exits_before_any_change() {
    for args in [&["--login-item"][..], &["--yes", "--login-item"][..]] {
        let home = TempDir::new().expect("temp home");
        let (bin, launchctl_log) = prepare(home.path());
        write_fake_launchctl(&bin, 0, 0);
        let plist = tray_plist(home.path());
        fs::create_dir_all(plist.parent().expect("LaunchAgents")).expect("LaunchAgents");
        let original = b"leave-this-login-item-alone\n";
        fs::write(&plist, original).expect("existing plist");
        let mut permissions = fs::metadata(&plist).expect("metadata").permissions();
        permissions.set_mode(0o640);
        fs::set_permissions(&plist, permissions).expect("chmod");
        let before = relative_files(home.path());

        let ran = run_at(
            &wame_bin(),
            home.path(),
            args,
            "y\n",
            &bin,
            &launchctl_log,
            false,
        );

        assert_eq!(
            ran.code, 1,
            "args {args:?}\nstdout {}\nstderr {}",
            ran.stdout, ran.stderr
        );
        assert_eq!(ran.stderr, format!("{REFUSAL}\n"), "args {args:?}");
        assert!(
            ran.stdout.is_empty(),
            "refusal must happen before the notice and the prompt\nargs {args:?}\n{}",
            ran.stdout
        );
        assert_eq!(relative_files(home.path()), before, "args {args:?}");
        assert_eq!(fs::read(&plist).expect("plist bytes"), original);
        assert_eq!(mode_bits(&plist), 0o640);
        assert!(!launchctl_log.exists(), "launchctl was invoked");
        assert!(
            !home
                .path()
                .join("Library/Application Support/wame")
                .exists()
        );
    }
}

#[test]
fn in_app_login_item_plist_has_the_contract_keys() {
    let (_root, exe, app) = place_app();
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    let plist = tray_plist(home.path());

    let ran = run_at(
        &exe,
        home.path(),
        &["--yes", "--login-item", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert!(
        ran.stdout
            .lines()
            .any(|line| line == format!("Login item: {}", plist.display())),
        "{}",
        ran.stdout
    );
    assert_login_item_plist(&plist, &app);
    assert!(
        !launchctl_log.exists(),
        "launchctl was invoked under WAME_TEST"
    );
    let mut names = Vec::new();
    for entry in fs::read_dir(plist.parent().expect("LaunchAgents")).expect("LaunchAgents") {
        names.push(
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(names, ["dev.wame.tray.plist".to_string()]);
}

#[test]
fn new_login_item_plist_is_mode_0600() {
    let (_root, exe, app) = place_app();
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    let plist = tray_plist(home.path());

    let ran = run_at(
        &exe,
        home.path(),
        &["--yes", "--login-item", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(mode_bits(&plist), 0o600);
    assert_login_item_plist(&plist, &app);
}

#[test]
fn existing_login_item_plist_keeps_its_mode() {
    let (_root, exe, app) = place_app();
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log) = prepare(home.path());
    write_fake_launchctl(&bin, 9, 9);
    let plist = tray_plist(home.path());
    fs::create_dir_all(plist.parent().expect("LaunchAgents")).expect("LaunchAgents");
    fs::write(&plist, b"previous-login-item").expect("previous plist");
    let mut permissions = fs::metadata(&plist).expect("metadata").permissions();
    permissions.set_mode(0o640);
    fs::set_permissions(&plist, permissions).expect("chmod previous");

    let ran = run_at(
        &exe,
        home.path(),
        &["--yes", "--login-item", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        false,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert_eq!(mode_bits(&plist), 0o640, "existing mode was not kept");
    assert_ne!(
        fs::read(&plist).expect("plist bytes"),
        b"previous-login-item"
    );
    assert_login_item_plist(&plist, &app);
}

#[test]
fn login_item_bootout_and_bootstrap_use_the_tray_label() {
    let (_root, exe, app) = place_app();
    let home = TempDir::new().expect("temp home");
    let (bin, launchctl_log) = prepare(home.path());
    write_fake_launchctl(&bin, 3, 0);
    let plist = tray_plist(home.path());

    let ran = run_at(
        &exe,
        home.path(),
        &["--yes", "--login-item", "--claude-desktop"],
        "",
        &bin,
        &launchctl_log,
        true,
    );

    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    assert_login_item_plist(&plist, &app);
    let text = fs::read_to_string(&launchctl_log).expect("launchctl log");
    let args: Vec<&str> = text.lines().collect();
    let uid = current_uid();
    let bootout = format!("gui/{uid}/{LABEL}");
    let domain = format!("gui/{uid}");
    let plist_arg = utf8(&plist);
    assert_eq!(
        args,
        [
            "bootout",
            bootout.as_str(),
            "bootstrap",
            domain.as_str(),
            plist_arg.as_str(),
        ],
        "{text}"
    );
}
