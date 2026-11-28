//! `sync --watch [--every]`.
//!
//! `WA_MCP_WATCH_ITERATIONS`, set on the `wa-mcp` process, caps how many syncs
//! the foreground loop runs before it exits. Unset, the loop repeats until
//! SIGINT or SIGTERM. Tests set `HOME` to a temp directory and never call
//! `launchctl`, `open`, or `claude`.

#[allow(dead_code)]
mod support;

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use rusqlite::{Connection, OpenFlags};
use support::fixture::{NewMessage, Options, build, insert_message, open_writer};
use tempfile::TempDir;

const INTERVAL: &str = "1s";
const MARK: &str = "watch-second-pass";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
    wall: Duration,
}

struct Summary {
    added: i64,
    updated: i64,
    removed: i64,
    duration_ms: u128,
}

struct LiveSource {
    _root: TempDir,
    database: PathBuf,
    writer: Connection,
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
fn watch_indexes_a_message_inserted_during_the_gap() {
    let home = TempDir::new().expect("home");
    let source = live_source();
    point_source_at(home.path(), &source.database);
    let started = Instant::now();
    let mut child = spawn(
        home.path(),
        &["sync", "--watch", "--every", INTERVAL],
        Some("2"),
    );
    let first = wait_for_prefix(&child.stdout, "duration_ms:", Duration::from_secs(30));
    assert_eq!(
        first
            .iter()
            .filter(|line| line.starts_with("chats:"))
            .count(),
        1,
        "first iteration did not finish alone: {first:?}"
    );
    let mut queued = Vec::new();
    while let Ok(line) = child.stdout.try_recv() {
        queued.push(line);
    }
    assert!(
        !queued.iter().any(|line| line.starts_with("chats:")),
        "second summary started before the interval elapsed: {queued:?}"
    );
    insert_marked(&source.writer);

    let status = wait_exit(&mut child.child, Duration::from_secs(30));
    let wall = started.elapsed();
    let stdout = finish_stdout(&first, &queued, &child.stdout);
    let stderr = drain(&child.stderr);
    assert_eq!(
        status.code(),
        Some(0),
        "stderr:\n{stderr}\nstdout:\n{stdout}"
    );
    assert!(stderr.is_empty(), "stderr:\n{stderr}");

    let summaries = summaries(&stdout);
    assert_eq!(summaries.len(), 2, "stdout:\n{stdout}");
    assert!(
        summaries[0].added > 0,
        "first sync added nothing:\n{stdout}"
    );
    assert_eq!(summaries[1].added, 1, "stdout:\n{stdout}");
    assert_eq!(summaries[1].updated, 0, "stdout:\n{stdout}");
    assert_eq!(summaries[1].removed, 0, "stdout:\n{stdout}");
    let work_ms = summaries
        .iter()
        .map(|summary| summary.duration_ms)
        .sum::<u128>();
    assert!(
        wall.as_millis() >= work_ms + 1_000,
        "the 1s interval was not spent between runs: wall {}ms, sync work {work_ms}ms",
        wall.as_millis()
    );
    assert!(
        wall.as_millis() < work_ms + 1_000 + 8_000,
        "slept much longer than 1s (wall {}ms, work {work_ms}ms); the 15m default may have been used",
        wall.as_millis()
    );
    assert!(
        index_texts(&index_db(home.path()))
            .iter()
            .any(|text| text == MARK)
    );
    assert!(
        snapshot_names(home.path()).is_empty(),
        "snapshot left behind"
    );
}

#[test]
fn watch_keeps_going_when_another_sync_holds_the_lock() {
    let home = TempDir::new().expect("home");
    let source = live_source();
    point_source_at(home.path(), &source.database);
    let lock_path = wa_mcp::cli::paths::app_dir_in(home.path()).join("index.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .expect("lock file");
    lock.try_lock().expect("take index lock");

    let ran = run(
        home.path(),
        &["sync", "--watch", "--every", INTERVAL],
        Some("2"),
        Duration::from_secs(20),
    );

    assert_eq!(
        ran.code, 0,
        "stderr:\n{}\nstdout:\n{}",
        ran.stderr, ran.stdout
    );
    assert_eq!(
        ran.stderr.matches("another sync is running").count(),
        2,
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        !ran.stdout.contains("messages added:"),
        "a locked run still printed a summary:\n{}",
        ran.stdout
    );
    assert!(
        ran.wall >= Duration::from_secs(1),
        "did not wait the interval after the first failure: {:?}",
        ran.wall
    );
    assert!(
        ran.wall < Duration::from_secs(12),
        "waited too long for two failed runs: {:?}",
        ran.wall
    );
    assert!(!index_db(home.path()).exists());
    drop(lock);
}

#[test]
fn watch_keeps_going_after_access_is_denied() {
    let home = TempDir::new().expect("home");
    let source = live_source();
    point_source_at(home.path(), &source.database);
    let original = fs::metadata(&source.database)
        .expect("metadata")
        .permissions()
        .mode();
    let _restore = RestoreMode {
        path: &source.database,
        mode: original,
    };
    fs::set_permissions(&source.database, fs::Permissions::from_mode(0o000)).expect("chmod");
    let denied = std::fs::File::open(&source.database).expect_err("mode 000");
    assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);

    let ran = run(
        home.path(),
        &["sync", "--watch", "--every", INTERVAL],
        Some("2"),
        Duration::from_secs(20),
    );

    assert_eq!(ran.code, 0, "stderr:\n{}", ran.stderr);
    assert_eq!(
        ran.stderr.matches("Permission denied").count(),
        2,
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        ran.wall >= Duration::from_secs(1),
        "did not continue after the first access failure: {:?}",
        ran.wall
    );
    assert!(!index_db(home.path()).exists());
    assert!(snapshot_names(home.path()).is_empty());
}

#[test]
fn sigterm_between_runs_exits_cleanly_and_releases_the_lock() {
    let home = TempDir::new().expect("home");
    let source = live_source();
    point_source_at(home.path(), &source.database);
    let mut child = spawn(home.path(), &["sync", "--watch"], None);
    let first = wait_for_prefix(&child.stdout, "duration_ms:", Duration::from_secs(30));
    assert_eq!(
        first
            .iter()
            .filter(|line| line.starts_with("chats:"))
            .count(),
        1,
        "{first:?}"
    );
    thread::sleep(Duration::from_millis(1500));
    let mut extra = Vec::new();
    while let Ok(line) = child.stdout.try_recv() {
        extra.push(line);
    }
    assert!(
        !extra.iter().any(|line| line.starts_with("chats:")),
        "a second run started within 1.5s, so the default interval is not 15m: {extra:?}"
    );
    let held = child.child.try_wait().expect("poll").is_none();
    assert!(held, "watch exited before SIGTERM");
    let lock_path = wa_mcp::cli::paths::app_dir_in(home.path()).join("index.lock");
    let probe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("index.lock");
    probe
        .try_lock()
        .expect("index.lock stayed held between runs");
    drop(probe);

    terminate(child.child.id());
    let status = wait_exit(&mut child.child, Duration::from_secs(5));
    let stdout = finish_stdout(&first, &extra, &child.stdout);
    let stderr = drain(&child.stderr);
    assert_eq!(
        status.code(),
        Some(0),
        "expected a clean exit, got {status}; stderr:\n{stderr}\nstdout:\n{stdout}"
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("chats:"))
            .count(),
        1,
        "stdout:\n{stdout}"
    );
    let index = index_db(home.path());
    assert_eq!(quick_check(&index), vec!["ok".to_string()]);
    assert!(!index.with_file_name("index.db.new").exists());
    assert!(snapshot_names(home.path()).is_empty());
    let again = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("index.lock after exit");
    again
        .try_lock()
        .expect("lock was not released when the process ended");
}

#[test]
fn a_bad_iteration_cap_exits_without_syncing() {
    let home = TempDir::new().expect("home");
    let ran = run(
        home.path(),
        &["sync", "--watch", "--every", INTERVAL],
        Some("nope"),
        Duration::from_secs(5),
    );
    assert_eq!(ran.code, 1, "stderr:\n{}", ran.stderr);
    assert!(
        ran.stderr.contains("WA_MCP_WATCH_ITERATIONS"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(
        !ran.stderr.contains("WhatsApp database not found"),
        "stderr:\n{}",
        ran.stderr
    );
    assert!(ran.stdout.is_empty(), "stdout:\n{}", ran.stdout);
}

fn unit() -> impl Strategy<Value = &'static str> + Clone {
    prop_oneof![Just("ms"), Just("s"), Just("m"), Just("h")]
}

fn watch_cases() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => (1u128..=1_000_000, unit()).prop_map(|(count, unit)| format!("{count}{unit}")),
        2 => (1u32..1_000, unit()).prop_map(|(count, unit)| format!("0{count}{unit}")),
        2 => (u128::from(u64::MAX) / 2..=u128::from(u64::MAX), unit())
            .prop_map(|(count, unit)| format!("{count}{unit}")),
        1 => unit().prop_map(|unit| format!("0{unit}")),
        1 => unit().prop_map(|unit| format!("00{unit}")),
        1 => Just(String::new()),
        2 => (0u32..20_000).prop_map(|count| count.to_string()),
        1 => (1u32..20_000).prop_map(|count| format!("{count}sec")),
        1 => (1u32..20_000).prop_map(|count| format!("{count}M")),
        1 => (1u32..20_000).prop_map(|count| format!(" {count}s")),
        1 => (1u32..20_000).prop_map(|count| format!("{count}s ")),
        1 => (1u32..20_000).prop_map(|count| format!("{count}.0s")),
        1 => (1u32..20_000).prop_map(|count| format!("+{count}s")),
    ]
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        cases: 48,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn every_interval_is_accepted_only_when_it_is_a_positive_duration(text in watch_cases()) {
        let home = TempDir::new().expect("home");
        let ran = run(
            home.path(),
            &["sync", "--watch", "--every", &text],
            Some("1"),
            Duration::from_secs(5),
        );
        match interval_millis(&text) {
            Some(_) => {
                prop_assert_eq!(ran.code, 0, "text {:?}\n{}", text, ran.stderr);
                prop_assert!(
                    ran.stderr.contains("WhatsApp database not found"),
                    "text {:?}\n{}",
                    text,
                    ran.stderr
                );
                prop_assert!(
                    !ran.stderr.contains("invalid sync interval"),
                    "text {:?}\n{}",
                    text,
                    ran.stderr
                );
            }
            None => {
                prop_assert_eq!(ran.code, 1, "text {:?}\n{}", text, ran.stderr);
                prop_assert!(
                    ran.stderr.contains("invalid sync interval"),
                    "text {:?}\n{}",
                    text,
                    ran.stderr
                );
                prop_assert!(
                    !ran.stderr.contains("Locations tried"),
                    "text {:?}\n{}",
                    text,
                    ran.stderr
                );
            }
        }
        prop_assert!(ran.stdout.is_empty(), "text {:?}\n{}", text, ran.stdout);
        prop_assert!(
            ran.wall < Duration::from_secs(4),
            "text {:?} took {:?}",
            text,
            ran.wall
        );
    }
}

/// Milliseconds of a `sync --every` value.
///
/// A value is a non-empty run of digits and one unit: `ms`, `s`, `m`, or `h`.
/// Zero and a product that does not fit in `u64` milliseconds are rejected.
/// This is the oracle for the CLI; it does not call the binary's parser.
fn interval_millis(text: &str) -> Option<u64> {
    let (digits, factor) = if let Some(rest) = text.strip_suffix("ms") {
        (rest, 1u128)
    } else if let Some(rest) = text.strip_suffix('h') {
        (rest, 3_600_000u128)
    } else if let Some(rest) = text.strip_suffix('m') {
        (rest, 60_000u128)
    } else if let Some(rest) = text.strip_suffix('s') {
        (rest, 1_000u128)
    } else {
        return None;
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let count: u128 = digits.parse().ok()?;
    let millis = count.checked_mul(factor)?;
    if millis == 0 || millis > u128::from(u64::MAX) {
        return None;
    }
    u64::try_from(millis).ok()
}

struct Watch {
    child: Child,
    stdout: Receiver<String>,
    stderr: Receiver<String>,
}

fn spawn(home: &Path, args: &[&str], iterations: Option<&str>) -> Watch {
    let mut child = command(home, args, iterations)
        .spawn()
        .expect("spawn wa-mcp");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    Watch {
        child,
        stdout: lines(stdout),
        stderr: lines(stderr),
    }
}

fn run(home: &Path, args: &[&str], iterations: Option<&str>, timeout: Duration) -> Ran {
    let started = Instant::now();
    let mut child = command(home, args, iterations)
        .spawn()
        .expect("spawn wa-mcp");
    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        let _ = out_tx.send(buf);
    });
    thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf);
        let _ = err_tx.send(buf);
    });
    let status = wait_exit(&mut child, timeout);
    let wall = started.elapsed();
    Ran {
        code: status
            .code()
            .unwrap_or_else(|| panic!("killed by signal: {status}")),
        stdout: out_rx.recv().expect("stdout"),
        stderr: err_rx.recv().expect("stderr"),
        wall,
    }
}

fn command(home: &Path, args: &[&str], iterations: Option<&str>) -> Command {
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("wa-mcp"));
    cmd.args(args)
        .env("HOME", home)
        .env_remove("WA_MCP_WATCH_ITERATIONS")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(iterations) = iterations {
        cmd.env("WA_MCP_WATCH_ITERATIONS", iterations);
    }
    cmd
}

fn lines(pipe: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn wait_for_prefix(rx: &Receiver<String>, prefix: &str, timeout: Duration) -> Vec<String> {
    let start = Instant::now();
    let mut seen = Vec::new();
    loop {
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            panic!("timed out waiting for {prefix:?}; saw {seen:?}");
        }
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                let matched = line.starts_with(prefix);
                seen.push(line);
                if matched {
                    return seen;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for {prefix:?}; saw {seen:?}");
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("stdout closed before {prefix:?}; saw {seen:?}");
            }
        }
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> ExitStatus {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("wa-mcp did not exit within {timeout:?}");
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(err) => panic!("wait: {err}"),
        }
    }
}

fn finish_stdout(first: &[String], queued: &[String], rest: &Receiver<String>) -> String {
    let mut lines = Vec::new();
    lines.extend(first.iter().cloned());
    lines.extend(queued.iter().cloned());
    loop {
        match rest.try_recv() {
            Ok(line) => lines.push(line),
            Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(20)),
            Err(TryRecvError::Disconnected) => break,
        }
    }
    lines.join("\n")
}

fn drain(rx: &Receiver<String>) -> String {
    let mut lines = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(line) => lines.push(line),
            Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(20)),
            Err(TryRecvError::Disconnected) => break,
        }
    }
    lines.join("\n")
}

fn terminate(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let pid = i32::try_from(pid).expect("pid fits in i32");
    // SAFETY: `pid` is the child `wa-mcp` we spawned, and 15 is SIGTERM.
    let rc = unsafe { kill(pid, 15) };
    assert_eq!(rc, 0, "SIGTERM {pid}");
}

fn summaries(stdout: &str) -> Vec<Summary> {
    let mut found = Vec::new();
    let mut current = String::new();
    for line in stdout.lines() {
        if line.starts_with("chats:") && !current.is_empty() {
            found.push(parse_summary(&current));
            current.clear();
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        found.push(parse_summary(&current));
    }
    found
}

fn parse_summary(stdout: &str) -> Summary {
    let mut added = None;
    let mut updated = None;
    let mut removed = None;
    let mut duration_ms = None;
    for line in stdout.lines() {
        if line.starts_with("warning: ") || line.starts_with("chats:") {
            continue;
        }
        let (key, value) = line
            .split_once(": ")
            .unwrap_or_else(|| panic!("unexpected summary line {line:?}\n{stdout}"));
        match key {
            "messages added" => added = Some(parse_i64(value)),
            "messages updated" => updated = Some(parse_i64(value)),
            "messages removed" => removed = Some(parse_i64(value)),
            "duration_ms" => duration_ms = Some(parse_u128(value)),
            other => panic!("unexpected summary field {other:?}\n{stdout}"),
        }
    }
    Summary {
        added: added.expect("messages added"),
        updated: updated.expect("messages updated"),
        removed: removed.expect("messages removed"),
        duration_ms: duration_ms.expect("duration_ms"),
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

fn live_source() -> LiveSource {
    let root = TempDir::new().expect("fixture dir");
    let fixture = build(
        root.path(),
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let writer = open_writer(&fixture).expect("writer");
    LiveSource {
        database: fixture.chat_storage,
        writer,
        _root: root,
    }
}

fn insert_marked(writer: &Connection) {
    let (chat, date): (i64, f64) = writer
        .query_row(
            "SELECT \"ZCHATSESSION\", \"ZMESSAGEDATE\" FROM \"ZWAMESSAGE\" ORDER BY \"Z_PK\" LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("seed message");
    insert_message(
        writer,
        &NewMessage {
            chat_pk: chat,
            text: Some(MARK.to_string()),
            is_from_me: true,
            cocoa_date: date,
            from_jid: None,
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .expect("insert");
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

fn toml_basic_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn index_db(home: &Path) -> PathBuf {
    wa_mcp::cli::paths::app_dir_in(home).join("index.db")
}

fn index_texts(index: &Path) -> Vec<String> {
    let conn = Connection::open_with_flags(index, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", index.display()));
    let mut stmt = conn.prepare("SELECT text FROM message").expect("prepare");
    let rows = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .expect("query");
    let mut texts: Vec<String> = rows.filter_map(|row| row.expect("text")).collect();
    texts.sort();
    texts
}

fn quick_check(index: &Path) -> Vec<String> {
    let conn = Connection::open_with_flags(index, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", index.display()));
    let mut stmt = conn.prepare("PRAGMA quick_check").expect("prepare");
    let rows = stmt.query_map([], |row| row.get(0)).expect("query");
    rows.map(|row| row.expect("quick_check")).collect()
}

fn snapshot_names(home: &Path) -> Vec<String> {
    let app = wa_mcp::cli::paths::app_dir_in(home);
    let mut names = Vec::new();
    let entries = match fs::read_dir(&app) {
        Ok(entries) => entries,
        Err(err) => panic!("read {}: {err}", app.display()),
    };
    for entry in entries {
        let name = entry.expect("entry").file_name();
        let name = name.to_string_lossy();
        if name.starts_with("snapshot-") {
            names.push(name.into_owned());
        }
    }
    names.sort();
    names
}
