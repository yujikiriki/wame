//! One-shot launch mode (`--sync-once`).
//!
//! Fake `wame` scripts live in a `tempfile` directory. They record their
//! arguments and exit. They are not the real `wame` binary and do not read
//! WhatsApp's data, LaunchAgents, or Claude's config. The tray process under
//! test gets `HOME` pointed at that directory and `WAME_TEST=1`.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use wame_tray::launch::{LaunchMode, launch_mode, sync_once};

/// Contract argv for the one shot: the single argument `sync`.
const SYNC_ARGV: &str = "sync\n";

const SUCCESS: i32 = 0;
const NOT_FOUND: i32 = 1;
const FAILURE: i32 = 3;

fn write_executable(dir: &Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("wame");
    fs::write(&path, body).expect("write fake wame");
    let mut permissions = fs::metadata(&path)
        .expect("fake wame metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).expect("chmod fake wame");
    path
}

fn shell_single_quote(text: &str) -> String {
    assert!(
        !text.contains('\''),
        "temp path must not contain a single quote: {text}"
    );
    format!("'{text}'")
}

fn script(dir: &Path, tail: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let argv_path = dir.join("argv.txt");
    let argv_sh = shell_single_quote(argv_path.to_str().expect("utf-8 argv path"));
    let body = format!("#!/bin/sh\nset -eu\nprintf '%s\\n' \"$@\" >> {argv_sh}\n{tail}");
    let bin = write_executable(dir, &body);
    (bin, argv_path)
}

fn run_sync_once(tail: &str) -> (i32, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let (bin, argv_path) = script(dir.path(), tail);
    let code = sync_once(Some(&bin));
    let recorded = fs::read_to_string(&argv_path).expect("argv record");
    (code, recorded)
}

struct TrayRun {
    code: i32,
    stdout: String,
    stderr: String,
    argv: String,
}

fn run_tray(args: &[&str], tail: &str) -> TrayRun {
    let dir = tempfile::tempdir().expect("temp dir");
    let (bin, argv_path) = script(dir.path(), tail);
    assert!(bin.is_file(), "fake wame must exist before launch");

    let mut command = Command::new(env!("CARGO_BIN_EXE_wame-tray"));
    command
        .args(args)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("WAME_TEST", "1")
        .env("WAME_BIN", &bin)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().expect("spawn wame-tray");
    let code = wait_for_exit(&mut child);
    let stdout = read_pipe(child.stdout.take());
    let stderr = read_pipe(child.stderr.take());
    let argv = fs::read_to_string(&argv_path).expect("argv record");
    TrayRun {
        code,
        stdout,
        stderr,
        argv,
    }
}

fn wait_for_exit(child: &mut Child) -> i32 {
    let start = Instant::now();
    let limit = Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code().expect("wame-tray exit status"),
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("wame-tray did not exit within {limit:?}");
            }
            Err(err) => panic!("wait wame-tray: {err}"),
        }
    }
}

fn read_pipe(pipe: Option<impl Read>) -> String {
    let mut pipe = pipe.expect("piped stdio");
    let mut buf = Vec::new();
    pipe.read_to_end(&mut buf).expect("read pipe");
    String::from_utf8(buf).expect("utf-8 pipe")
}

#[test]
fn sync_once_runs_sync_exactly_once_and_returns_zero() {
    let (code, argv) = run_sync_once("printf '%s\\n' 'child-stdout'\nexit 0\n");
    assert_eq!(code, SUCCESS);
    assert_eq!(argv, SYNC_ARGV);
}

#[test]
fn sync_once_returns_the_failing_child_exit_code() {
    let (code, argv) =
        run_sync_once("printf '%s\\n' 'child-stdout'\nprintf '%s\\n' 'child-stderr' >&2\nexit 3\n");
    assert_eq!(code, FAILURE);
    assert_eq!(argv, SYNC_ARGV);
}

#[test]
fn missing_binary_returns_1() {
    assert_eq!(sync_once(None), NOT_FOUND);

    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("wame");
    assert!(!missing.exists());
    assert_eq!(sync_once(Some(&missing)), NOT_FOUND);
}

#[test]
fn launch_mode_is_menu_unless_an_argument_equals_sync_once() {
    let cases: &[(&[&str], LaunchMode)] = &[
        (&[], LaunchMode::Menu),
        (&["--help"], LaunchMode::Menu),
        (&["--sync"], LaunchMode::Menu),
        (&["sync"], LaunchMode::Menu),
        (&["--sync-once-extra"], LaunchMode::Menu),
        (&["--sync-once"], LaunchMode::SyncOnce),
        (&["--sync-once", "--ignored"], LaunchMode::SyncOnce),
        (&["before", "--sync-once"], LaunchMode::SyncOnce),
        (&["before", "--sync-once", "after"], LaunchMode::SyncOnce),
    ];

    for (args, expected) in cases {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        assert_eq!(launch_mode(owned), *expected, "args={args:?}");
    }
}

#[test]
fn sync_once_argument_anywhere_runs_sync_once_and_returns_its_exit_code() {
    let args = ["before", "--sync-once", "after"];

    let ok = run_tray(&args, "printf '%s\\n' 'child-stdout'\nexit 0\n");
    assert_eq!(ok.code, SUCCESS);
    assert_eq!(ok.argv, SYNC_ARGV);
    assert_eq!(ok.stdout, "");
    assert_eq!(ok.stderr, "");

    let failed = run_tray(
        &args,
        "printf '%s\\n' 'child-stdout'\nprintf '%s\\n' 'child-stderr' >&2\nexit 3\n",
    );
    assert_eq!(failed.code, FAILURE);
    assert_eq!(failed.argv, SYNC_ARGV);
    assert_eq!(failed.stdout, "");
    assert_eq!(
        failed.stderr, "",
        "child stderr must be captured and dropped"
    );
}
