//! Contract checks for `.github/workflows/ci.yml`.
//!
//! The expected shape comes from `specs/003-wame-installer/contracts/release-pipeline.md`
//! (`ci.yml`) and from the `cargo-deny` version named in `deny.toml`. Expected
//! lines are not copied out of the workflow file.
//!
//! `uses:` pins go through [`uses_lines`] and [`is_pinned_sha`], which ignore a
//! `uses:` line buried in a `run: |` block. Trigger filters, permission grants,
//! runners, and step order are matched on the remaining lines.

#[allow(dead_code)]
mod support;

use support::repo_files::{is_pinned_sha, jobs_without_permissions, read_repo_file, uses_lines};

const WORKFLOW_PATH: &str = ".github/workflows/ci.yml";
const CHECKOUT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const MSRV_INSTALL: &str = "rustup toolchain install 1.89 --profile minimal";
const MSRV_BUILD: &str = "cargo +1.89 build -p wame --locked";

const FILTER_KEYS: [&str; 4] = ["branches:", "paths:", "tags:", "types:"];

#[test]
fn oracle_accepts_push_and_pull_request_without_branch_filters() {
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
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = trigger_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_permissions_are_contents_read() {
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = permission_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_runs_on_macos_14() {
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = runner_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_pins_checkout_without_persisting_credentials() {
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = uses_violations(&yaml);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
}

#[test]
fn ci_workflow_installs_pinned_cargo_deny_runs_the_gate_and_builds_wame_on_1_89() {
    let minor = documented_deny_minor(&read_repo_file("deny.toml"));
    let yaml = read_repo_file(WORKFLOW_PATH);
    let found = step_violations(&yaml, &minor);
    assert!(found.is_empty(), "{found:?}\n{yaml}");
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

fn assert_no_violations(yaml: &str, deny_minor: &str) {
    let found = violations(yaml, deny_minor);
    assert!(
        found.is_empty(),
        "oracle rejected a workflow that meets the contract:\n{}\n---\n{yaml}",
        found.join("\n")
    );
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
    ordered.sort();
    ordered == ["pull_request", "push"]
}

fn trigger_events(yaml: &str) -> Result<Vec<String>, String> {
    let section = top_level_block(yaml, "on").ok_or_else(|| "missing top-level on:".to_string())?;
    let mut section_lines = section.lines();
    let header = section_lines
        .next()
        .ok_or_else(|| "missing top-level on:".to_string())?;
    let inline = header
        .trim()
        .strip_prefix("on:")
        .ok_or_else(|| "on: is not a key".to_string())?
        .trim();
    if !inline.is_empty() {
        if let Some(items) = bracket_items(inline) {
            let extra = section_lines.any(|line| {
                let trimmed = line.trim();
                !trimmed.is_empty() && !trimmed.starts_with('#')
            });
            if extra {
                return Err(
                    "on: list must not also set a branches, paths, tags, or types filter"
                        .to_string(),
                );
            }
            return Ok(items);
        }
        if is_bare_event(inline) {
            return Ok(vec![inline.to_string()]);
        }
        return Err(format!(
            "on: value {inline:?} filters push or pull_request; every branch must run"
        ));
    }
    if section_has_filter(&section) {
        return Err(
            "push and pull_request must cover every branch, with no branches, paths, tags, or types filter"
                .to_string(),
        );
    }
    let mut events = Vec::new();
    for line in section_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) || !value.trim().is_empty() {
            continue;
        }
        events.push(key.to_string());
    }
    Ok(events)
}

fn section_has_filter(section: &str) -> bool {
    section.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return false;
        }
        FILTER_KEYS.iter().any(|key| trimmed.starts_with(key))
    })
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
    let lines: Vec<&str> = yaml.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            index += 1;
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("permissions:") else {
            index += 1;
            continue;
        };
        let inline = unquote(strip_comment(rest).trim());
        if !inline.is_empty() {
            blocks.push(inline_grant(inline));
            index += 1;
            continue;
        }
        let parent_indent = leading_indent(lines[index]);
        index += 1;
        let mut grants = Vec::new();
        while index < lines.len() {
            let child = lines[index];
            if child.trim().is_empty() || child.trim().starts_with('#') {
                index += 1;
                continue;
            }
            if leading_indent(child) <= parent_indent {
                break;
            }
            if let Some(pair) = split_simple(child.trim()) {
                grants.push(pair);
            }
            index += 1;
        }
        blocks.push(grants);
    }
    blocks
}

fn inline_grant(value: &str) -> Vec<(String, String)> {
    match split_simple(value) {
        Some((key, child)) => vec![(key, child)],
        None => vec![(value.to_string(), String::new())],
    }
}

fn split_simple(content: &str) -> Option<(String, String)> {
    let (key, value) = content.split_once(':')?;
    let key = unquote(key.trim());
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some((
        key.to_string(),
        unquote(strip_comment(value).trim()).to_string(),
    ))
}

fn runner_violations(yaml: &str) -> Vec<String> {
    let labels = runner_labels(yaml);
    if labels.is_empty() {
        return vec!["runs-on must be macos-14".to_string()];
    }
    if labels.iter().any(|label| label != "macos-14") {
        return vec![format!("runs-on must be macos-14, found {labels:?}")];
    }
    Vec::new()
}

fn runner_labels(yaml: &str) -> Vec<String> {
    yaml.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let rest = trimmed.strip_prefix("runs-on:")?;
            Some(unquote(strip_comment(rest).trim()).to_string())
        })
        .collect()
}

fn uses_violations(yaml: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut saw_checkout = false;
    for (line_no, action, git_ref) in uses_lines(yaml) {
        if is_local_or_docker(&action) {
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
        if !is_pinned_sha(&git_ref) {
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
    let lines: Vec<&str> = yaml.lines().collect();
    let mut saw = false;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim_start();
        if !(trimmed.starts_with("- ") && trimmed.contains("actions/checkout@")) {
            index += 1;
            continue;
        }
        saw = true;
        let indent = leading_indent(line);
        let mut sets_false = false;
        index += 1;
        while index < lines.len() {
            let next = lines[index];
            let next_trimmed = next.trim();
            if !next_trimmed.is_empty() && !next_trimmed.starts_with('#') {
                let next_indent = leading_indent(next);
                if next_indent <= indent && next.trim_start().starts_with("- ") {
                    break;
                }
            }
            if persist_credentials_false(next) {
                sets_false = true;
            }
            index += 1;
        }
        if !sets_false {
            return false;
        }
    }
    saw
}

fn persist_credentials_false(line: &str) -> bool {
    let Some(rest) = line.trim().strip_prefix("persist-credentials:") else {
        return false;
    };
    unquote(strip_comment(rest).trim()) == "false"
}

fn step_violations(yaml: &str, deny_minor: &str) -> Vec<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let mut found = Vec::new();
    if lines.iter().any(|line| {
        !is_blank_or_comment(line)
            && line.contains("cargo-deny")
            && line.contains("cargo install")
            && deny_install_version(line, deny_minor).is_none()
    }) {
        found.push(format!(
            "cargo-deny install must use --locked and --version {deny_minor}.<patch>"
        ));
    }
    let checkout = line_index(&lines, |line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("- ") && trimmed.contains("actions/checkout@")
    });
    let stable = line_index(&lines, is_preinstalled_stable);
    let deny = line_index(&lines, |line| {
        deny_install_version(line, deny_minor).is_some()
    });
    let gate = line_index(&lines, |line| {
        line.split_whitespace()
            .any(|token| token == "scripts/gate.sh")
    });
    let msrv_install = line_index(&lines, |line| line.contains(MSRV_INSTALL));
    let msrv_build = line_index(&lines, |line| line.contains(MSRV_BUILD));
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
    if let Some(indexes) = order.into_iter().collect::<Option<Vec<_>>>()
        && indexes.windows(2).any(|pair| pair[0] >= pair[1])
    {
        found.push(
            "steps must run in order: checkout, stable rustup, pinned cargo-deny, scripts/gate.sh, 1.89 toolchain, cargo +1.89 build -p wame --locked"
                .to_string(),
        );
    }
    if !first_step_is_checkout(&lines) {
        found.push("checkout must be the first step".to_string());
    }
    found
}

fn first_step_is_checkout(lines: &[&str]) -> bool {
    let Some(line) = lines.iter().find(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("- uses:") || trimmed.starts_with("- run:")
    }) else {
        return true;
    };
    let trimmed = line.trim_start();
    trimmed.starts_with("- uses:") && trimmed.contains("actions/checkout@")
}

fn is_preinstalled_stable(line: &str) -> bool {
    let tokens: Vec<&str> = line.split_whitespace().collect();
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
{on_section}permissions:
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

fn top_level_block(yaml: &str, key: &str) -> Option<String> {
    let header = format!("{key}:");
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines
        .iter()
        .position(|line| *line == header || line.starts_with(&format!("{header} ")))?;
    let mut end = lines.len();
    for (offset, line) in lines[start + 1..].iter().enumerate() {
        if line.is_empty() || line.starts_with('#') || line.starts_with([' ', '\t']) {
            continue;
        }
        end = start + 1 + offset;
        break;
    }
    Some(lines[start..end].join("\n"))
}

fn line_index(lines: &[&str], pred: impl Fn(&str) -> bool) -> Option<usize> {
    lines
        .iter()
        .position(|line| !is_blank_or_comment(line) && pred(line))
}

fn is_blank_or_comment(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

fn is_bare_event(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(':')
        && !value.contains('[')
        && !value.chars().any(char::is_whitespace)
}

fn bracket_items(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    let inner = value.strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    Some(
        inner
            .split(',')
            .map(|part| unquote(strip_comment(part).trim()).to_string())
            .filter(|part| !part.is_empty())
            .collect(),
    )
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}

fn strip_comment(value: &str) -> &str {
    match value.split_once(" #") {
        Some((head, _)) => head.trim_end(),
        None => value.trim_end(),
    }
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
