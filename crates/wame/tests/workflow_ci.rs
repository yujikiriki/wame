//! Contract checks for `.github/workflows/ci.yml`.
//!
//! The expected shape comes from `contracts/release-pipeline.md` (`ci.yml`) and
//! from the `cargo-deny` version named in `deny.toml`. Expected lines are not
//! copied out of the workflow file.
//!
//! `uses:` pins go through [`uses_lines`]. Local (`./`, `$/`) and `docker://`
//! actions have an empty ref and are skipped before the pin check. A `run: |`
//! block hides the keys that follow it from that helper, so `persist-credentials`
//! is read from the file text.

#[allow(dead_code)]
mod support;

use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use support::repo_files::{is_pinned_sha, jobs_without_permissions, read_repo_file, uses_lines};
use tempfile::TempDir;

const WORKFLOW_PATH: &str = ".github/workflows/ci.yml";
const CHECKOUT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const MSRV_INSTALL: &str = "rustup toolchain install 1.89 --profile minimal";
const MSRV_BUILD: &str = "cargo +1.89 build -p wame --locked";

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
    // variables before that guard is released. Tests in this binary are the
    // only code that takes the lock.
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

struct KeyLine {
    indent: usize,
    key: String,
    value: String,
    raw: String,
}

fn violations(yaml: &str, deny_minor: &str) -> Vec<String> {
    let mut found = Vec::new();
    found.extend(trigger_violations(yaml));
    found.extend(permission_violations(yaml));
    found.extend(runner_violations(yaml));
    found.extend(uses_violations(yaml));
    found.extend(step_violations(yaml, deny_minor));
    found
}

fn trigger_violations(yaml: &str) -> Vec<String> {
    match trigger_events(yaml) {
        Ok(events) if is_push_and_pull_request(&events) => Vec::new(),
        Ok(events) => vec![format!(
            "trigger events are {events:?}; expected push and pull_request on every branch"
        )],
        Err(reason) => vec![reason],
    }
}

fn is_push_and_pull_request(events: &[String]) -> bool {
    let mut ordered = events.to_vec();
    ordered.sort_unstable();
    ordered == ["pull_request", "push"]
}

fn trigger_events(yaml: &str) -> Result<Vec<String>, String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines
        .iter()
        .position(|line| {
            !is_blank_or_comment(line)
                && indent_of(line) == 0
                && split_kv(line).is_some_and(|(_, key, _)| key == "on")
        })
        .ok_or_else(|| "missing top-level on:".to_string())?;
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| !is_blank_or_comment(line) && indent_of(line) == 0)
        .map(|(index, _)| index)
        .unwrap_or(lines.len());
    let body = &lines[start..end];
    let (_, _, value) = split_kv(body[0]).ok_or_else(|| "on: is not a key".to_string())?;
    if let Some(events) = parse_flow_seq(&value) {
        let extra = body.iter().skip(1).any(|line| !is_blank_or_comment(line));
        if extra {
            return Err(
                "on: list must not also set a branches, paths, tags, or types filter".to_string(),
            );
        }
        return Ok(events);
    }
    if !is_open_value(&value) {
        if is_bare_event(&value) {
            return Ok(vec![value]);
        }
        return Err(format!(
            "on: value {value:?} filters push or pull_request; every branch must run"
        ));
    }
    let event_indent = body
        .iter()
        .skip(1)
        .filter(|line| !is_blank_or_comment(line))
        .map(|line| indent_of(line))
        .min()
        .ok_or_else(|| "on: has no events".to_string())?;
    let mut events = Vec::new();
    let mut filtered = false;
    for line in body.iter().skip(1) {
        if is_blank_or_comment(line) {
            continue;
        }
        let indent = indent_of(line);
        if indent > event_indent {
            filtered = true;
            continue;
        }
        let Some((_, key, child)) = split_kv(line) else {
            continue;
        };
        if !is_open_value(&child) {
            filtered = true;
        }
        events.push(key);
    }
    if filtered {
        return Err(
            "push and pull_request must cover every branch, with no branches, paths, tags, or types filter"
                .to_string(),
        );
    }
    Ok(events)
}

fn permission_violations(yaml: &str) -> Vec<String> {
    let mut found = Vec::new();
    let missing = jobs_without_permissions(yaml);
    if !missing.is_empty() {
        found.push(format!("jobs without permissions: {missing:?}"));
    }
    let blocks = permission_blocks(yaml);
    if blocks.is_empty() {
        found.push("permissions must be contents: read".to_string());
        return found;
    }
    let expected = vec![("contents".to_string(), "read".to_string())];
    for block in blocks {
        if block != expected {
            found.push(format!(
                "permissions must be contents: read, found {block:?}"
            ));
        }
    }
    found
}

fn permission_blocks(yaml: &str) -> Vec<Vec<(String, String)>> {
    let keys = keys_outside_blocks(yaml);
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < keys.len() {
        if keys[index].key != "permissions" {
            index += 1;
            continue;
        }
        let parent = &keys[index];
        if !parent.value.is_empty() {
            blocks.push(inline_grant(&parent.value));
            index += 1;
            continue;
        }
        let parent_indent = parent.indent;
        let mut grants = Vec::new();
        index += 1;
        while index < keys.len() && keys[index].indent > parent_indent {
            grants.push((keys[index].key.clone(), keys[index].value.clone()));
            index += 1;
        }
        blocks.push(grants);
    }
    blocks
}

fn inline_grant(value: &str) -> Vec<(String, String)> {
    split_colon(value)
        .map(|(key, child)| vec![(key, child)])
        .unwrap_or_else(|| vec![(value.to_string(), String::new())])
}

fn runner_violations(yaml: &str) -> Vec<String> {
    let labels: Vec<String> = keys_outside_blocks(yaml)
        .into_iter()
        .filter(|line| line.key == "runs-on")
        .map(|line| line.value)
        .collect();
    if labels.is_empty() {
        return vec!["runs-on must be macos-14".to_string()];
    }
    if labels.iter().any(|label| label != "macos-14") {
        return vec![format!("runs-on must be macos-14, found {labels:?}")];
    }
    Vec::new()
}

fn uses_violations(yaml: &str) -> Vec<String> {
    let mut found = Vec::new();
    let uses = uses_lines(yaml);
    let mut saw_checkout = false;
    for (line_no, action, git_ref) in &uses {
        if is_local_or_docker(action) {
            if !git_ref.is_empty() {
                found.push(format!(
                    "line {line_no}: local or docker action {action} should not carry a ref"
                ));
            }
            continue;
        }
        if action == "actions/checkout" {
            saw_checkout = true;
        }
        if !is_pinned_sha(git_ref) {
            found.push(format!(
                "line {line_no}: {action}@{git_ref} is not pinned to a 40-hex commit"
            ));
        }
        let raw = yaml.lines().nth(line_no - 1).unwrap_or("");
        if !has_version_comment(raw) {
            found.push(format!(
                "line {line_no}: {action} is missing a # vX.Y.Z comment"
            ));
        }
    }
    if !saw_checkout {
        found.push("actions/checkout step is missing".to_string());
    }
    if !checkout_sets_persist_credentials_false(yaml) {
        found.push("checkout must set persist-credentials: false".to_string());
    }
    found
}

fn is_local_or_docker(action: &str) -> bool {
    action.starts_with("./") || action.starts_with("$/") || action.starts_with("docker://")
}

fn has_version_comment(line: &str) -> bool {
    let Some((_, comment)) = line.rsplit_once('#') else {
        return false;
    };
    let Some(version) = comment.trim().strip_prefix('v') else {
        return false;
    };
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn checkout_sets_persist_credentials_false(yaml: &str) -> bool {
    let keys = keys_outside_blocks(yaml);
    let mut saw_checkout = false;
    for (index, line) in keys.iter().enumerate() {
        if !(line.key == "uses" && line.value.starts_with("actions/checkout@")) {
            continue;
        }
        saw_checkout = true;
        let step_end = keys[index + 1..]
            .iter()
            .position(|later| step_starts(&later.raw))
            .map(|offset| index + 1 + offset)
            .unwrap_or(keys.len());
        let sets_false = keys[index..step_end]
            .iter()
            .any(|later| later.key == "persist-credentials" && later.value == "false");
        if !sets_false {
            return false;
        }
    }
    saw_checkout
}

fn step_violations(yaml: &str, deny_minor: &str) -> Vec<String> {
    let keys = keys_outside_blocks(yaml);
    let mut found = Vec::new();
    let checkout = keys.iter().position(|line| {
        step_starts(&line.raw) && line.key == "uses" && line.value.starts_with("actions/checkout@")
    });
    let stable = keys.iter().position(is_preinstalled_stable);
    let deny = keys
        .iter()
        .position(|line| deny_install_version(&line.raw, deny_minor).is_some());
    let gate = keys.iter().position(|line| {
        line.value
            .split_whitespace()
            .any(|token| token == "scripts/gate.sh")
    });
    let msrv_install = keys.iter().position(|line| line.raw.contains(MSRV_INSTALL));
    let msrv_build = keys.iter().position(|line| line.raw.contains(MSRV_BUILD));

    if keys.iter().any(|line| {
        line.raw.contains("cargo-deny")
            && line.raw.contains("cargo install")
            && deny_install_version(&line.raw, deny_minor).is_none()
    }) {
        found.push(format!(
            "cargo-deny install must use --locked and --version {deny_minor}.<patch>"
        ));
    }
    if checkout.is_none() {
        found.push("the first steps must check out the repository".to_string());
    }
    if stable.is_none() {
        found.push("stable toolchain must be selected with the preinstalled rustup".to_string());
    }
    if deny.is_none() {
        found.push(format!(
            "cargo-deny must be installed at pinned version {deny_minor}.<patch> with --locked"
        ));
    }
    if gate.is_none() {
        found.push("workflow must run scripts/gate.sh".to_string());
    }
    if msrv_install.is_none() {
        found.push(format!("workflow must run {MSRV_INSTALL}"));
    }
    if msrv_build.is_none() {
        found.push(format!("workflow must run {MSRV_BUILD}"));
    }
    let order = [checkout, stable, deny, gate, msrv_install, msrv_build];
    if order.iter().all(Option::is_some) {
        let indexes: Vec<usize> = order.iter().map(|slot| slot.expect("present")).collect();
        if indexes.windows(2).any(|pair| pair[0] >= pair[1]) {
            found.push(
                "steps must run in order: checkout, stable rustup, pinned cargo-deny, scripts/gate.sh, 1.89 toolchain, cargo +1.89 build -p wame --locked"
                    .to_string(),
            );
        }
    }
    if let Some(first) = keys
        .iter()
        .find(|line| step_starts(&line.raw) && is_step_command(line))
    {
        let checkout_first = first.key == "uses" && first.value.starts_with("actions/checkout@");
        if !checkout_first {
            found.push("checkout must be the first step".to_string());
        }
    }
    found
}

fn is_preinstalled_stable(line: &KeyLine) -> bool {
    let tokens: Vec<&str> = line.raw.split_whitespace().collect();
    let rustup = tokens.contains(&"rustup");
    let stable = tokens.contains(&"stable");
    let msrv = tokens.iter().any(|token| token.contains("1.89"));
    rustup && stable && !msrv
}

fn deny_install_version(line: &str, deny_minor: &str) -> Option<String> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if !tokens.contains(&"cargo") || !tokens.contains(&"install") || !tokens.contains(&"cargo-deny")
    {
        return None;
    }
    if !tokens.contains(&"--locked") {
        return None;
    }
    let version = version_flag(&tokens)?;
    if is_pinned_deny_version(&version, deny_minor) {
        Some(version)
    } else {
        None
    }
}

fn version_flag(tokens: &[&str]) -> Option<String> {
    for (index, token) in tokens.iter().enumerate() {
        if *token == "--version" {
            return tokens.get(index + 1).map(|version| (*version).to_string());
        }
        if let Some(version) = token.strip_prefix("--version=") {
            return Some(version.to_string());
        }
    }
    None
}

fn is_pinned_deny_version(version: &str, deny_minor: &str) -> bool {
    let Some(rest) = version.strip_prefix(deny_minor) else {
        return false;
    };
    let Some(patch) = rest.strip_prefix('.') else {
        return false;
    };
    !patch.is_empty() && !patch.contains('.') && patch.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_step_command(line: &KeyLine) -> bool {
    line.key == "uses" || line.key == "run"
}

fn step_starts(raw: &str) -> bool {
    raw.trim_start().starts_with("- ")
}

fn keys_outside_blocks(yaml: &str) -> Vec<KeyLine> {
    let mut keys = Vec::new();
    let mut block_floor: Option<usize> = None;
    for raw in yaml.lines() {
        if let Some(floor) = block_floor {
            if raw.trim().is_empty() || indent_of(raw) > floor {
                continue;
            }
            block_floor = None;
        }
        if is_blank_or_comment(raw) {
            continue;
        }
        let Some((indent, key, value)) = split_kv(raw) else {
            continue;
        };
        if is_block_header(&value) {
            block_floor = Some(indent);
        }
        keys.push(KeyLine {
            indent,
            key,
            value,
            raw: raw.to_string(),
        });
    }
    keys
}

fn documented_deny_minor(deny_toml: &str) -> String {
    let mut versions = Vec::new();
    let needle = "cargo-deny ";
    for line in deny_toml.lines() {
        let mut rest = line;
        while let Some(found) = rest.find(needle) {
            rest = &rest[found + needle.len()..];
            let version: String = rest
                .chars()
                .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
                .collect();
            let version = version.trim_end_matches('.').to_string();
            if !version.is_empty() {
                versions.push(version);
            }
        }
    }
    assert!(
        !versions.is_empty(),
        "deny.toml must name the cargo-deny version it was written for"
    );
    let minor = versions[0].clone();
    assert!(
        versions.iter().all(|version| version == &minor),
        "deny.toml names more than one cargo-deny version: {versions:?}"
    );
    assert_eq!(
        minor.split('.').count(),
        2,
        "deny.toml cargo-deny version should be major.minor, got {minor}"
    );
    minor
}

fn sample_workflow(on_section: &str, deny_minor: &str) -> String {
    format!(
        "\
name: ci
{on_section}
permissions:
  contents: read
jobs:
  gate:
    runs-on: macos-14
    steps:
      - uses: actions/checkout@{CHECKOUT_SHA} # v4.2.2
        with:
          persist-credentials: false
      - run: rustup default stable
      - run: cargo install cargo-deny --version {deny_minor}.9 --locked
      - run: scripts/gate.sh
      - run: {MSRV_INSTALL}
      - run: {MSRV_BUILD}
      - uses: ./.github/actions/local
      - uses: docker://alpine:3.8
      - run: |
          echo uses: actions/checkout@v1
          echo persist-credentials: false
        if: always()
"
    )
}

fn job_level_permissions_workflow(deny_minor: &str) -> String {
    format!(
        "\
name: ci
on:
  push:
  pull_request:
jobs:
  gate:
    permissions:
      contents: read
    runs-on: macos-14
    steps:
      - uses: actions/checkout@{CHECKOUT_SHA} # v4.2.2
        with:
          persist-credentials: false
      - run: rustup default stable
      - run: cargo install --locked --version {deny_minor}.0 cargo-deny
      - run: scripts/gate.sh
      - run: {MSRV_INSTALL}
      - run: {MSRV_BUILD}
"
    )
}

fn split_kv(line: &str) -> Option<(usize, String, String)> {
    let indent = indent_of(line);
    let content = line.get(indent..)?.trim_end();
    if content.is_empty() || content.starts_with('#') {
        return None;
    }
    let (key, value) = split_colon(content)?;
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return None;
    }
    Some((indent, unquote(&key).to_string(), value))
}

fn split_colon(content: &str) -> Option<(String, String)> {
    let colon = content.find(':')?;
    let key = unquote(content[..colon].trim()).to_string();
    let value = strip_inline_comment(content[colon + 1..].trim()).trim();
    Some((key, unquote(value).to_string()))
}

fn strip_inline_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    let mut single = false;
    let mut double = false;
    for (index, byte) in bytes.iter().copied().enumerate() {
        match byte {
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            b'#' if !single
                && !double
                && (index == 0 || bytes[index - 1].is_ascii_whitespace()) =>
            {
                return value[..index].trim_end();
            }
            _ => {}
        }
    }
    value.trim_end()
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return &value[1..bytes.len() - 1];
        }
    }
    value
}

fn is_block_header(value: &str) -> bool {
    let mut chars = value.chars();
    if !matches!(chars.next(), Some('|' | '>')) {
        return false;
    }
    match chars.next() {
        None => true,
        Some('+' | '-') => matches!(chars.next(), None | Some('1'..='9')),
        Some('1'..='9') => matches!(chars.next(), None | Some('+' | '-')),
        _ => false,
    }
}

fn is_open_value(value: &str) -> bool {
    matches!(value, "" | "{}" | "~" | "null")
}

fn is_bare_event(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(':')
        && !value.contains('[')
        && !value.chars().any(char::is_whitespace)
}

fn parse_flow_seq(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    let inner = value.strip_prefix('[')?.strip_suffix(']')?;
    Some(
        inner
            .split(',')
            .map(|part| unquote(part.trim()).to_string())
            .filter(|part| !part.is_empty())
            .collect(),
    )
}

fn is_blank_or_comment(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

fn indent_of(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() && (bytes[index] == b' ' || bytes[index] == b'\t') {
        index += 1;
    }
    if bytes.get(index) == Some(&b'-') && matches!(bytes.get(index + 1), Some(b' ' | b'\t')) {
        index += 2;
        while index < bytes.len() && (bytes[index] == b' ' || bytes[index] == b'\t') {
            index += 1;
        }
    }
    index
}

fn assert_no_violations(yaml: &str, deny_minor: &str) {
    let found = violations(yaml, deny_minor);
    assert!(
        found.is_empty(),
        "oracle rejected a workflow that meets the contract:\n{}\n---\n{yaml}",
        found.join("\n")
    );
}

#[test]
fn oracle_accepts_push_and_pull_request_without_branch_filters() {
    let _env = isolate_process_env();
    let minor = documented_deny_minor(&read_repo_file("deny.toml"));
    assert_no_violations(
        &sample_workflow("on:\n  push:\n  pull_request:\n", &minor),
        &minor,
    );
    assert_no_violations(
        &sample_workflow("on: [push, pull_request]\n", &minor),
        &minor,
    );
    assert_no_violations(&job_level_permissions_workflow(&minor), &minor);
}

#[test]
fn oracle_rejects_a_filtered_unpinned_workflow() {
    let _env = isolate_process_env();
    let minor = documented_deny_minor(&read_repo_file("deny.toml"));
    let yaml = "\
name: bad
on:
  push:
    branches: [master]
  pull_request:
jobs:
  gate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4 # v4
        with:
          persist-credentials: true
      - uses: docker://alpine:3.8
      - uses: ./.github/actions/local
      - run: cargo install cargo-deny
      - run: cargo build -p wame
";
    let found = violations(yaml, &minor);
    let joined = found.join("\n");
    assert!(
        joined.contains("every branch"),
        "branch filter was accepted:\n{joined}"
    );
    assert!(
        joined.contains("permissions"),
        "missing permissions was accepted:\n{joined}"
    );
    assert!(
        joined.contains("jobs without permissions"),
        "job permissions helper was not applied:\n{joined}"
    );
    assert!(
        joined.contains("macos-14"),
        "ubuntu runner was accepted:\n{joined}"
    );
    assert!(
        joined.contains("actions/checkout@v4"),
        "tag ref was accepted:\n{joined}"
    );
    assert!(
        joined.contains("# vX.Y.Z"),
        "short version comment was accepted:\n{joined}"
    );
    assert!(
        joined.contains("persist-credentials: false"),
        "persisted credentials were accepted:\n{joined}"
    );
    assert!(
        joined.contains("cargo-deny"),
        "floating cargo-deny install was accepted:\n{joined}"
    );
    assert!(
        joined.contains("scripts/gate.sh"),
        "missing gate was accepted:\n{joined}"
    );
    assert!(
        joined.contains(MSRV_INSTALL),
        "missing 1.89 toolchain was accepted:\n{joined}"
    );
    assert!(
        joined.contains(MSRV_BUILD),
        "missing 1.89 build was accepted:\n{joined}"
    );
    assert!(
        !joined.contains("docker://"),
        "docker action was pin-checked:\n{joined}"
    );
    assert!(
        !joined.contains(".github/actions/local"),
        "local action was pin-checked:\n{joined}"
    );
}

#[test]
fn ci_workflow_triggers_on_every_push_and_pull_request() {
    let _env = isolate_process_env();
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = trigger_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_permissions_are_contents_read() {
    let _env = isolate_process_env();
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = permission_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_runs_on_macos_14() {
    let _env = isolate_process_env();
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = runner_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_pins_checkout_without_persisting_credentials() {
    let _env = isolate_process_env();
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = uses_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_installs_pinned_cargo_deny_runs_the_gate_and_builds_wame_on_1_89() {
    let _env = isolate_process_env();
    let minor = documented_deny_minor(&read_repo_file("deny.toml"));
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = step_violations(&yaml, &minor);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}
