//! Contract checks for `.github/workflows/pages.yml`.
//!
//! The oracle is the release-pipeline contract: trigger, permissions, artifact
//! path, and pinned actions are read off the workflow text. Expected values are
//! not taken from the workflow's own comments or from a second copy of the file.

// `support` also exports the chat fixture, which this binary does not call.
#[allow(dead_code)]
mod support;

use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use support::repo_files::{
    is_pinned_sha, jobs_without_permissions, read_repo_file, repo_root, uses_lines,
};
use tempfile::TempDir;

const WORKFLOW_PATH: &str = ".github/workflows/pages.yml";

const PINNED_ACTIONS: [&str; 4] = [
    "actions/checkout",
    "actions/configure-pages",
    "actions/upload-pages-artifact",
    "actions/deploy-pages",
];

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestEnv {
    _guard: MutexGuard<'static, ()>,
    previous_home: Option<OsString>,
    previous_test: Option<OsString>,
    _home: TempDir,
}

struct Item {
    line: usize,
    indent: usize,
    key: String,
    value: String,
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

fn load_workflow() -> (TestEnv, String) {
    let env = isolate_process_env();
    let path = repo_root().join(WORKFLOW_PATH);
    assert!(path.is_file(), "missing pages workflow at {WORKFLOW_PATH}");
    (env, read_repo_file(WORKFLOW_PATH))
}

fn parse(yaml: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for (index, line) in yaml.lines().enumerate() {
        let Some((indent, content)) = meaningful(line) else {
            continue;
        };
        let (body, is_sequence) = sequence_body(content);
        if let Some((key, raw_value)) = split_key(body) {
            items.push(Item {
                line: index + 1,
                indent,
                key: key.to_string(),
                value: unquote(strip_inline_comment(raw_value).trim()).to_string(),
            });
        } else if is_sequence {
            items.push(Item {
                line: index + 1,
                indent,
                key: String::new(),
                value: unquote(strip_inline_comment(body).trim()).to_string(),
            });
        }
    }
    items
}

fn meaningful(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_end_matches('\r');
    let indent = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let content = line[indent..].trim_end();
    if content.is_empty() || content.starts_with('#') {
        None
    } else {
        Some((indent, content))
    }
}

fn sequence_body(content: &str) -> (&str, bool) {
    match content.strip_prefix("- ") {
        Some(rest) => (rest.trim_start(), true),
        None if content == "-" => ("", true),
        None => (content, false),
    }
}

fn split_key(content: &str) -> Option<(&str, &str)> {
    let bytes = content.as_bytes();
    let mut quote = None;
    for (index, byte) in bytes.iter().copied().enumerate() {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'\'' || byte == b'"' => quote = Some(byte),
            None if byte == b':' => {
                let key = content[..index].trim();
                if key.is_empty() || key.bytes().any(|byte| byte.is_ascii_whitespace()) {
                    return None;
                }
                return Some((key, content[index + 1..].trim_start()));
            }
            None => {}
        }
    }
    None
}

fn strip_inline_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    let mut quote = None;
    for (index, byte) in bytes.iter().copied().enumerate() {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'\'' || byte == b'"' => quote = Some(byte),
            None if byte == b'#' && (index == 0 || bytes[index - 1].is_ascii_whitespace()) => {
                return value[..index].trim_end();
            }
            None => {}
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

fn child_end(items: &[Item], parent: usize) -> usize {
    let indent = items[parent].indent;
    let mut end = parent + 1;
    while end < items.len() && items[end].indent > indent {
        end += 1;
    }
    end
}

fn direct_indices(items: &[Item], parent: usize) -> Vec<usize> {
    let start = parent + 1;
    let end = child_end(items, parent);
    if start >= end {
        return Vec::new();
    }
    let Some(min_indent) = items[start..end].iter().map(|item| item.indent).min() else {
        return Vec::new();
    };
    (start..end)
        .filter(|index| items[*index].indent == min_indent)
        .collect()
}

fn find_top(items: &[Item], key: &str) -> Option<usize> {
    items
        .iter()
        .position(|item| item.indent == 0 && item.key == key)
}

fn find_direct(items: &[Item], parent: usize, key: &str) -> Option<usize> {
    direct_indices(items, parent)
        .into_iter()
        .find(|index| items[*index].key == key)
}

fn string_list(items: &[Item], index: usize) -> Vec<String> {
    let value = items[index].value.trim();
    if let Some(flow) = flow_sequence(value) {
        return flow;
    }
    direct_indices(items, index)
        .into_iter()
        .filter(|child| items[*child].key.is_empty())
        .map(|child| items[child].value.clone())
        .collect()
}

fn flow_sequence(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if !value.starts_with('[') || !value.ends_with(']') {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    Some(
        inner
            .split(',')
            .map(|part| unquote(part.trim()).to_string())
            .collect(),
    )
}

fn scalar_or_child(items: &[Item], index: usize, child_key: &str) -> String {
    let value = items[index].value.trim();
    if !value.is_empty() {
        return unquote(value).to_string();
    }
    find_direct(items, index, child_key)
        .map(|child| unquote(items[child].value.trim()).to_string())
        .unwrap_or_default()
}

fn jobs(items: &[Item]) -> Vec<usize> {
    let Some(jobs_index) = find_top(items, "jobs") else {
        return Vec::new();
    };
    direct_indices(items, jobs_index)
        .into_iter()
        .filter(|index| !items[*index].key.is_empty())
        .collect()
}

fn steps_of(items: &[Item], job: usize) -> Vec<usize> {
    let Some(steps) = find_direct(items, job, "steps") else {
        return Vec::new();
    };
    direct_indices(items, steps)
}

fn uses_value(items: &[Item], step: usize) -> Option<&str> {
    if items[step].key == "uses" {
        return Some(items[step].value.as_str());
    }
    find_direct(items, step, "uses").map(|index| items[index].value.as_str())
}

fn action_name(uses_value: &str) -> &str {
    uses_value
        .split_once('@')
        .map_or(uses_value, |(name, _)| name)
}

fn step_input(items: &[Item], step: usize, name: &str) -> Option<String> {
    let with = find_direct(items, step, "with")?;
    find_direct(items, with, name).map(|index| unquote(items[index].value.trim()).to_string())
}

fn step_with_action(items: &[Item], action: &str) -> Option<usize> {
    jobs(items).into_iter().find_map(|job| {
        steps_of(items, job)
            .into_iter()
            .find(|step| uses_value(items, *step).is_some_and(|uses| action_name(uses) == action))
    })
}

fn version_comment(line: &str) -> bool {
    let Some(hash) = line.find('#') else {
        return false;
    };
    if hash == 0 || !line.as_bytes()[hash - 1].is_ascii_whitespace() {
        return false;
    }
    let comment = line[hash + 1..].trim();
    let Some(rest) = comment.strip_prefix('v') else {
        return false;
    };
    let mut parts = rest.split('.');
    let Some(major) = parts.next() else {
        return false;
    };
    let Some(minor) = parts.next() else {
        return false;
    };
    let Some(patch) = parts.next() else {
        return false;
    };
    parts.next().is_none()
        && [major, minor, patch]
            .into_iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

#[test]
fn pages_workflow_triggers_on_master_site_pushes_and_dispatch() {
    let (_env, text) = load_workflow();
    let items = parse(&text);
    let Some(on) = find_top(&items, "on") else {
        panic!("line 1: missing top-level on");
    };
    let Some(push) = find_direct(&items, on, "push") else {
        panic!("line {}: push trigger is missing", items[on].line);
    };
    let Some(branches) = find_direct(&items, push, "branches") else {
        panic!("line {}: push.branches is missing", items[push].line);
    };
    assert_eq!(
        string_list(&items, branches),
        vec!["master".to_string()],
        "line {}: push branches",
        items[branches].line
    );
    let Some(paths) = find_direct(&items, push, "paths") else {
        panic!("line {}: push.paths is missing", items[push].line);
    };
    assert_eq!(
        string_list(&items, paths),
        vec!["site/**".to_string()],
        "line {}: push paths",
        items[paths].line
    );
    assert!(
        find_direct(&items, on, "workflow_dispatch").is_some(),
        "line {}: workflow_dispatch trigger is missing",
        items[on].line
    );
}

#[test]
fn pages_workflow_permissions_are_pages_and_id_token_write() {
    let (_env, text) = load_workflow();
    let items = parse(&text);
    assert_eq!(
        jobs_without_permissions(&text),
        Vec::<String>::new(),
        "every job must declare permissions"
    );
    let Some(permissions) = find_top(&items, "permissions") else {
        panic!("missing top-level permissions");
    };
    let mut pairs: Vec<(String, String)> = direct_indices(&items, permissions)
        .into_iter()
        .filter(|index| !items[*index].key.is_empty())
        .map(|index| {
            (
                items[index].key.clone(),
                unquote(items[index].value.trim()).to_string(),
            )
        })
        .collect();
    pairs.sort();
    assert_eq!(
        pairs,
        vec![
            ("contents".to_string(), "read".to_string()),
            ("id-token".to_string(), "write".to_string()),
            ("pages".to_string(), "write".to_string()),
        ]
    );
    let Some(concurrency) = find_top(&items, "concurrency") else {
        panic!("missing concurrency");
    };
    assert_eq!(scalar_or_child(&items, concurrency, "group"), "pages");
}

#[test]
fn pages_workflow_uploads_the_site_directory() {
    let (_env, text) = load_workflow();
    let items = parse(&text);
    let Some(step) = step_with_action(&items, "actions/upload-pages-artifact") else {
        panic!("upload-pages-artifact step is missing");
    };
    assert_eq!(
        step_input(&items, step, "path").as_deref(),
        Some("site"),
        "line {}: artifact path",
        items[step].line
    );
}

#[test]
fn pages_workflow_pins_every_action_to_a_commit() {
    let (_env, text) = load_workflow();
    let found = uses_lines(&text);
    let mut actions = Vec::new();
    for (line_no, action, git_ref) in &found {
        let source = text
            .lines()
            .nth(line_no - 1)
            .unwrap_or_else(|| panic!("uses line {line_no} is out of range"));
        if git_ref.is_empty() {
            actions.push(action.clone());
            continue;
        }
        assert!(
            is_pinned_sha(git_ref),
            "line {line_no}: {action}@{git_ref} is not a 40-hex commit"
        );
        assert!(
            version_comment(source),
            "line {line_no}: pinned action needs a `# vX.Y.Z` comment"
        );
        actions.push(action.clone());
    }
    assert_eq!(actions, PINNED_ACTIONS);
}

#[test]
fn pages_workflow_deploys_from_macos_14_github_pages_environment() {
    let (_env, text) = load_workflow();
    let items = parse(&text);
    let job_ids = jobs(&items);
    assert!(!job_ids.is_empty(), "pages workflow needs a deploy job");
    for job in &job_ids {
        let Some(runs_on) = find_direct(&items, *job, "runs-on") else {
            panic!(
                "line {}: job {} has no runs-on",
                items[*job].line, items[*job].key
            );
        };
        assert_eq!(
            unquote(items[runs_on].value.trim()),
            "macos-14",
            "line {}: runs-on",
            items[runs_on].line
        );
    }
    let Some(step) = step_with_action(&items, "actions/deploy-pages") else {
        panic!("deploy-pages step is missing");
    };
    let Some(checkout) = step_with_action(&items, "actions/checkout") else {
        panic!("checkout step is missing");
    };
    assert_eq!(
        step_input(&items, checkout, "persist-credentials").as_deref(),
        Some("false"),
        "line {}: checkout must not persist credentials",
        items[checkout].line
    );
    let deploy_job = job_ids.into_iter().find(|job| {
        steps_of(&items, *job).into_iter().any(|step_index| {
            uses_value(&items, step_index)
                .is_some_and(|uses| action_name(uses) == "actions/deploy-pages")
        })
    });
    let Some(deploy_job) = deploy_job else {
        panic!(
            "line {}: deploy-pages is not inside a job",
            items[step].line
        );
    };
    let Some(environment) = find_direct(&items, deploy_job, "environment") else {
        panic!(
            "line {}: deploy job has no github-pages environment",
            items[deploy_job].line
        );
    };
    assert_eq!(
        scalar_or_child(&items, environment, "name"),
        "github-pages",
        "line {}: environment",
        items[environment].line
    );
}
