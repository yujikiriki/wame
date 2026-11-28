//! The tray runner against fake `wame` scripts.
//!
//! Scripts live in a `tempfile` directory created by the test. They are not the
//! real `wame` binary and do not read WhatsApp's data or LaunchAgents.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use wame_tray::runner::{Job, Outcome};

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

fn run_script(body: &str, job: Job) -> Outcome {
    let dir = tempfile::tempdir().expect("temp dir");
    let script = format!("#!/bin/sh\nset -eu\n{body}");
    let bin = write_executable(dir.path(), &script);
    wame_tray::runner::run(&bin, job)
}

fn shell_single_quote(text: &str) -> String {
    assert!(
        !text.contains('\''),
        "temp path must not contain a single quote: {text}"
    );
    format!("'{text}'")
}

const STATUS_BODY: &str = concat!(
    r#"{"last_sync_at":"2026-11-28T14:02:11Z","#,
    r#""newest_message_at":"2026-11-28T13:58:40Z","#,
    r#""oldest_message_at":"2019-03-02T09:11:05Z","#,
    r#""chats":40,"messages":1200,"index_age_seconds":733,"warnings":[]}"#,
);

#[test]
fn status_json_ok_returns_the_stdout_unchanged() {
    let fixture: serde_json::Value =
        serde_json::from_str(STATUS_BODY).expect("status fixture is one json object");
    assert_eq!(fixture["chats"], 40);
    assert_eq!(fixture["messages"], 1200);
    assert_eq!(fixture["index_age_seconds"], 733);
    assert_eq!(fixture["last_sync_at"], "2026-11-28T14:02:11Z");
    assert_eq!(fixture["warnings"], serde_json::json!([]));
    assert!(fixture.get("newest_message_at").is_some());
    assert!(fixture.get("oldest_message_at").is_some());

    let outcome = run_script(&format!("printf '%s\\n' '{STATUS_BODY}'\n"), Job::Status);
    match outcome {
        Outcome::Ok { stdout } => {
            assert_eq!(stdout, format!("{STATUS_BODY}\n"));
            let returned: serde_json::Value =
                serde_json::from_str(stdout.trim()).expect("runner stdout is json");
            assert_eq!(returned["chats"], fixture["chats"]);
            assert_eq!(returned["messages"], fixture["messages"]);
            assert_eq!(returned["index_age_seconds"], fixture["index_age_seconds"]);
            assert_eq!(returned["warnings"], fixture["warnings"]);
        }
        other => panic!("expected Ok, got {other:?}"),
    }
}

#[test]
fn busy_when_stderr_says_another_sync_is_running() {
    let outcome = run_script(
        "printf '%s\\n' 'error: another sync is running' >&2\nexit 1\n",
        Job::Sync,
    );
    assert_eq!(outcome, Outcome::Busy);
}

#[test]
fn not_built_when_stderr_has_the_index_message() {
    let outcome = run_script(
        "printf '%s\\n' 'The index has not been built yet. Run: wame sync' >&2\nexit 1\n",
        Job::Status,
    );
    assert_eq!(outcome, Outcome::NotBuilt);
}

#[test]
fn generic_failure_keeps_only_the_first_non_empty_stderr_line() {
    let payload = "x".repeat(100);
    let expected: String = payload.chars().take(80).collect();
    assert_eq!(expected.chars().count(), 80);
    assert!(!expected.contains("ignored"));
    assert!(!expected.starts_with("error:"));

    let outcome = run_script(
        &format!("printf '%s\\n' '' 'error: {payload}' 'ignored tail' >&2\nexit 3\n"),
        Job::Sync,
    );
    assert_eq!(outcome, Outcome::Failed { line: expected });
}

#[test]
fn status_exit_zero_with_garbage_is_unexpected_and_other_jobs_keep_stdout() {
    let body = "printf '%s\\n' 'not json at all'\nexit 0\n";
    assert_eq!(run_script(body, Job::Status), Outcome::Unexpected);
    assert_eq!(
        run_script(body, Job::Sync),
        Outcome::Ok {
            stdout: "not json at all\n".to_string(),
        }
    );
}

#[test]
fn missing_binary_is_not_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("wame");
    assert!(!missing.exists());
    assert_eq!(
        wame_tray::runner::run(&missing, Job::Doctor),
        Outcome::NotFound
    );
}

#[test]
fn doctor_exit_one_with_a_fail_line_returns_the_stdout() {
    let outcome = run_script(
        "printf '%s\\n' 'index: FAIL stale'\nprintf '%s\\n' 'doctor: required checks failed' >&2\nexit 1\n",
        Job::Doctor,
    );
    assert_eq!(
        outcome,
        Outcome::Ok {
            stdout: "index: FAIL stale\n".to_string(),
        }
    );
}

#[test]
fn recorded_argv_is_the_contract_and_the_environment_is_inherited() {
    let dir = tempfile::tempdir().expect("temp dir");
    let argv_path = dir.path().join("argv.txt");
    let path_path = dir.path().join("path.txt");
    let argv_sh = shell_single_quote(argv_path.to_str().expect("utf-8 argv path"));
    let path_sh = shell_single_quote(path_path.to_str().expect("utf-8 path file"));
    let body = format!(
        "\
#!/bin/sh
set -eu
printf '%s' \"${{PATH-}}\" > {path_sh}
printf '%s\\n' \"$@\" > {argv_sh}
case \"$1\" in
  status)
    printf '%s\\n' '{{\"last_sync_at\":null,\"index_age_seconds\":0,\"chats\":1,\"messages\":2,\"warnings\":[]}}'
    ;;
  doctor)
    printf '%s\\n' 'database: ok'
    ;;
esac
exit 0
"
    );
    let bin = write_executable(dir.path(), &body);
    let expected_path = std::env::var("PATH").unwrap_or_default();
    let expected = [
        (Job::Status, "status\n--json\n"),
        (Job::Sync, "sync\n"),
        (Job::FullSync, "sync\n--full\n"),
        (Job::Doctor, "doctor\n"),
        (Job::ConfigPath, "config\n--path\n"),
    ];

    for (job, args) in expected {
        let _ = fs::remove_file(&argv_path);
        let outcome = wame_tray::runner::run(&bin, job);
        let recorded = fs::read_to_string(&argv_path).expect("argv record");
        assert_eq!(recorded, args, "{job:?}");
        for line in recorded.lines() {
            assert_ne!(line, "chats");
            assert_ne!(line, "search");
        }
        assert_eq!(
            fs::read_to_string(&path_path).expect("inherited PATH record"),
            expected_path,
            "{job:?} environment"
        );
        if job == Job::Status {
            assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        }
    }
}
