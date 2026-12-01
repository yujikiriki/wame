//! Oracles for the shared repository-file helpers.
//!
//! Expected workflow lines are counted by hand from the inline strings. The
//! helpers are not asked what the expected value should be.

// This binary does not call the chat fixture that `support` also exports.
#[allow(dead_code)]
mod support;

use std::ffi::OsString;
use std::fs;
use std::path::Component;
use std::sync::{Mutex, MutexGuard};

use support::repo_files::{
    is_pinned_sha, jobs_without_permissions, read_repo_file, repo_root, uses_lines,
};
use tempfile::TempDir;

const PINNED_SHA: &str = "8f4b7f84864484a7bf31766abe9204da3cbe65b3";

const USES_YAML: &str = "\
name: Example
on: push
# - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
jobs:
  build:
    runs-on: macos-15
    steps:
      - uses: actions/checkout@8f4b7f84864484a7bf31766abe9204da3cbe65b3 # v6.0.0
        with:
          persist-credentials: false
      - name: local
        uses: ./.github/actions/my-action
      - uses: docker://alpine:3.8
      - run: echo uses: actions/checkout@bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
      - run: |
          uses: actions/checkout@cccccccccccccccccccccccccccccccccccccccc
      - uses: actions/setup-go@v5
      - uses: '$/.github/actions/my-action'
      - uses: \"actions/aws/ec2@main\"
";

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestEnv {
    _guard: MutexGuard<'static, ()>,
    previous_home: Option<OsString>,
    previous_test: Option<OsString>,
    _home: TempDir,
}

fn isolate_process_env() -> TestEnv {
    let home = TempDir::new().expect("temp home");
    let guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let previous_home = std::env::var_os("HOME");
    let previous_test = std::env::var_os("WAME_TEST");
    // SAFETY: ENV_LOCK is held until TestEnv drops, and drop restores both
    // variables before that guard is released. Integration tests in this
    // binary are the only code that takes the lock.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("WAME_TEST", "1");
    }
    TestEnv {
        _guard: guard,
        previous_home,
        previous_test,
        _home: home,
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        // SAFETY: `_guard` is still held; fields drop only after this impl returns.
        unsafe {
            restore_var("HOME", self.previous_home.take());
            restore_var("WAME_TEST", self.previous_test.take());
        }
    }
}

/// Restores one environment variable.
///
/// # Safety
///
/// The caller must hold `ENV_LOCK` so no other test in this process reads or
/// writes the same variable while it is being replaced.
unsafe fn restore_var(name: &str, previous: Option<OsString>) {
    match previous {
        Some(value) => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::set_var(name, value) }
        }
        None => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::remove_var(name) }
        }
    }
}

#[test]
fn repo_root_is_the_workspace_that_contains_both_crates() {
    let _env = isolate_process_env();
    let root = repo_root();
    assert!(root.is_absolute());
    assert!(
        root.components()
            .all(|component| { !matches!(component, Component::ParentDir | Component::CurDir) })
    );
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("workspace Cargo.toml");
    assert!(
        manifest.contains("[workspace]"),
        "repo root Cargo.toml is not the workspace manifest:\n{manifest}"
    );
    assert!(
        manifest.contains("members = [\"crates/wame\", \"crates/wame-tray\"]"),
        "workspace members missing:\n{manifest}"
    );
    let package =
        fs::read_to_string(root.join("crates/wame/Cargo.toml")).expect("package manifest");
    assert!(package.contains("name = \"wame\""));
    assert!(!package.contains("[workspace]"));
}

#[test]
fn read_repo_file_returns_each_manifest_text() {
    let _env = isolate_process_env();
    let workspace = read_repo_file("Cargo.toml");
    assert!(workspace.contains("[workspace]"));
    assert!(workspace.contains("members = [\"crates/wame\", \"crates/wame-tray\"]"));
    assert!(workspace.contains("resolver = \"3\""));
    assert!(workspace.contains("edition = \"2024\""));
    assert!(!workspace.contains("rust-version = \"1.89\""));

    let package = read_repo_file("crates/wame/Cargo.toml");
    assert!(package.contains("name = \"wame\""));
    assert!(package.contains("rust-version = \"1.89\""));
    assert!(!package.contains("[workspace]"));
    assert_ne!(workspace, package);

    let root = repo_root();
    let via_fs = fs::read_to_string(root.join("Cargo.toml")).expect("workspace Cargo.toml");
    assert_eq!(workspace, via_fs);
}

#[test]
#[should_panic(expected = "must stay inside the repository")]
fn read_repo_file_rejects_a_parent_directory() {
    let _env = isolate_process_env();
    read_repo_file("../not-in-this-repo-t002.txt");
}

#[test]
#[should_panic(expected = "must stay inside the repository")]
fn read_repo_file_rejects_an_absolute_path() {
    let _env = isolate_process_env();
    read_repo_file("/no/such/wame-t002/file");
}

#[test]
#[should_panic(expected = "missing-t002.txt")]
fn read_repo_file_missing_file_panics() {
    let _env = isolate_process_env();
    read_repo_file("missing-t002.txt");
}

#[test]
fn uses_lines_keep_source_order_and_split_action_from_ref() {
    let _env = isolate_process_env();
    assert_eq!(PINNED_SHA.len(), 40);
    let found = uses_lines(USES_YAML);
    assert_eq!(
        found,
        vec![
            (8, "actions/checkout".to_string(), PINNED_SHA.to_string()),
            (12, "./.github/actions/my-action".to_string(), String::new(),),
            (13, "docker://alpine:3.8".to_string(), String::new()),
            (17, "actions/setup-go".to_string(), "v5".to_string()),
            (18, "$/.github/actions/my-action".to_string(), String::new(),),
            (19, "actions/aws/ec2".to_string(), "main".to_string()),
        ]
    );
    assert!(is_pinned_sha(&found[0].2));
    assert!(!is_pinned_sha(&found[3].2));

    let reusable = "\
jobs:
  call:
    uses: org/repo/.github/workflows/ci.yml@0123456789abcdef0123456789abcdef01234567
";
    assert_eq!(
        uses_lines(reusable),
        vec![(
            3,
            "org/repo/.github/workflows/ci.yml".to_string(),
            "0123456789abcdef0123456789abcdef01234567".to_string(),
        )]
    );
}

#[test]
fn empty_input_has_no_uses_lines() {
    let _env = isolate_process_env();
    assert_eq!(uses_lines(""), Vec::<(usize, String, String)>::new());
    assert_eq!(
        uses_lines("name: only\non: push\n"),
        Vec::<(usize, String, String)>::new()
    );
}

#[test]
fn is_pinned_sha_is_forty_lowercase_hex_digits() {
    let _env = isolate_process_env();
    assert_eq!(PINNED_SHA.len(), 40);
    assert!(
        PINNED_SHA
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    let mut uppercase_first = PINNED_SHA.to_string();
    uppercase_first.replace_range(0..1, "A");
    let cases = [
        (PINNED_SHA.to_string(), true),
        ("0".repeat(40), true),
        ("a".repeat(40), true),
        ("f".repeat(40), true),
        ("0123456789abcdef0123456789abcdef01234567".to_string(), true),
        (PINNED_SHA.to_ascii_uppercase(), false),
        (uppercase_first, false),
        (PINNED_SHA[..39].to_string(), false),
        (format!("{PINNED_SHA}a"), false),
        ("v6".to_string(), false),
        ("v6.2.0".to_string(), false),
        ("main".to_string(), false),
        (String::new(), false),
        (format!("{PINNED_SHA} "), false),
        (format!("{PINNED_SHA}\n"), false),
        ("g".repeat(40), false),
        (
            format!("{}g{}", &PINNED_SHA[..20], &PINNED_SHA[..19]),
            false,
        ),
    ];
    for (git_ref, pinned) in cases {
        assert_eq!(is_pinned_sha(&git_ref), pinned, "{git_ref:?}");
    }
}

#[test]
fn jobs_without_permissions_follow_job_level_keys() {
    let _env = isolate_process_env();
    assert_eq!(
        jobs_without_permissions(""),
        Vec::<String>::new(),
        "empty workflow"
    );
    assert_eq!(
        jobs_without_permissions("name: only\non: push\n"),
        Vec::<String>::new(),
        "no jobs map"
    );

    let workflow_level = "\
name: CI
on: push
permissions:
  contents: read
jobs:
  build:
    runs-on: macos-15
  package:
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(workflow_level),
        Vec::<String>::new(),
        "top-level permissions cover every job"
    );

    let permissions_after_jobs = "\
name: Late
on: push
jobs:
  build:
    runs-on: macos-15
permissions: read-all
";
    assert_eq!(
        jobs_without_permissions(permissions_after_jobs),
        Vec::<String>::new(),
        "top-level permissions may follow jobs"
    );

    let quoted_workflow_permissions = "\
\"permissions\":
  contents: read
jobs:
  \"build-image\":
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(quoted_workflow_permissions),
        Vec::<String>::new(),
        "quoted top-level permissions key"
    );

    let one_job_sets_permissions = "\
name: Release
on:
  push:
    tags: ['v*']
jobs:
  publish:
    runs-on: macos-15
    steps:
      - run: echo publish
  notify:
    permissions: contents: write
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(one_job_sets_permissions),
        vec!["publish".to_string()]
    );

    let source_order = "\
jobs:
  zebra:
    runs-on: macos-15
  alpha:
    permissions: { contents: read }
    runs-on: macos-15
  middle:
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(source_order),
        vec!["zebra".to_string(), "middle".to_string()]
    );

    let comment_is_not_a_key = "\
jobs:
  build:
    # permissions: contents: read
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(comment_is_not_a_key),
        vec!["build".to_string()]
    );

    let echo_is_not_a_key = "\
jobs:
  build:
    runs-on: macos-15
    steps:
      - run: echo permissions: contents: read
";
    assert_eq!(
        jobs_without_permissions(echo_is_not_a_key),
        vec!["build".to_string()]
    );

    let step_level_permissions = "\
name: Deep
on: push
jobs:
  build:
    runs-on: macos-15
    steps:
      - name: nope
        permissions:
          contents: read
";
    assert_eq!(
        jobs_without_permissions(step_level_permissions),
        vec!["build".to_string()],
        "a permissions key nested under steps is not job-level"
    );

    let input_named_permissions = "\
name: NestedKey
on:
  workflow_dispatch:
    inputs:
      permissions:
        description: not a token permission
        required: false
jobs:
  build:
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(input_named_permissions),
        vec!["build".to_string()],
        "an inputs key named permissions is not workflow-level"
    );

    let quoted_job = "\
jobs:
  \"build-image\":
    runs-on: macos-15
";
    assert_eq!(
        jobs_without_permissions(quoted_job),
        vec!["build-image".to_string()]
    );

    let crlf = "name: CI\r\non: push\r\njobs:\r\n  build:\r\n    runs-on: macos-15\r\n";
    assert_eq!(jobs_without_permissions(crlf), vec!["build".to_string()]);
}
