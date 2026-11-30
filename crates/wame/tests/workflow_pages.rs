//! Contract checks for `.github/workflows/pages.yml`.
//!
//! Expected phrases come from `specs/003-wame-installer/contracts/release-pipeline.md`
//! (`pages.yml`). `uses:` pins and whether each job has `permissions:` go through
//! `support::repo_files`. Branch lists, permission grants, and step inputs are
//! read off the file lines. Expected values are the contract's, not a second
//! copy of the workflow.

#[allow(dead_code)]
mod support;

use support::repo_files::{is_pinned_sha, jobs_without_permissions, read_repo_file, uses_lines};

const WORKFLOW_PATH: &str = ".github/workflows/pages.yml";

const PINNED_ACTIONS: [&str; 4] = [
    "actions/checkout",
    "actions/configure-pages",
    "actions/upload-pages-artifact",
    "actions/deploy-pages",
];

fn workflow() -> String {
    read_repo_file(WORKFLOW_PATH)
}

#[test]
fn pages_workflow_triggers_on_master_site_pushes_and_dispatch() {
    let on = top_level_section(&workflow(), "on");
    let push =
        block_from_key(&on, "push").unwrap_or_else(|| panic!("push trigger is missing\n{on}"));
    let branches =
        list_under(&push, "branches").unwrap_or_else(|| panic!("push.branches is missing\n{push}"));
    assert_eq!(
        branches,
        vec!["master".to_string()],
        "push branches\n{push}"
    );
    let paths =
        list_under(&push, "paths").unwrap_or_else(|| panic!("push.paths is missing\n{push}"));
    assert_eq!(paths, vec!["site/**".to_string()], "push paths\n{push}");
    assert!(
        on.lines()
            .any(|line| line.trim().starts_with("workflow_dispatch:")),
        "workflow_dispatch trigger is missing\n{on}"
    );
}

#[test]
fn pages_workflow_permissions_are_pages_and_id_token_write() {
    let text = workflow();
    assert_eq!(
        jobs_without_permissions(&text),
        Vec::<String>::new(),
        "every job must declare permissions"
    );
    let mut pairs = permission_entries(&top_level_section(&text, "permissions"));
    pairs.sort();
    assert_eq!(
        pairs,
        vec![
            ("contents".to_string(), "read".to_string()),
            ("id-token".to_string(), "write".to_string()),
            ("pages".to_string(), "write".to_string()),
        ]
    );
    assert_eq!(
        concurrency_group(&top_level_section(&text, "concurrency")),
        "pages"
    );
}

#[test]
fn pages_workflow_uploads_the_site_directory() {
    let step = step_with(
        &workflow_steps(&workflow()),
        "actions/upload-pages-artifact",
    );
    assert_eq!(
        mapping_value(&step, "path").as_deref(),
        Some("site"),
        "artifact path\n{step}"
    );
}

#[test]
fn pages_workflow_pins_every_action_to_a_commit() {
    let text = workflow();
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
    let text = workflow();
    let jobs = child_blocks(&top_level_section(&text, "jobs"));
    assert!(!jobs.is_empty(), "pages workflow needs a deploy job");
    for job in &jobs {
        assert_eq!(
            direct_child_value(job, "runs-on").as_deref(),
            Some("macos-14"),
            "runs-on\n{job}"
        );
    }
    let steps = workflow_steps(&text);
    let checkout = step_with(&steps, "actions/checkout@");
    assert_eq!(
        mapping_value(&checkout, "persist-credentials").as_deref(),
        Some("false"),
        "checkout must not persist credentials\n{checkout}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step.contains("actions/deploy-pages")),
        "deploy-pages step is missing"
    );
    let deploy = jobs
        .iter()
        .find(|job| job.contains("actions/deploy-pages"))
        .unwrap_or_else(|| panic!("deploy-pages is not inside a job"));
    assert_eq!(
        environment_name(deploy),
        "github-pages",
        "environment\n{deploy}"
    );
}

fn top_level_section(yaml: &str, key: &str) -> String {
    let header = format!("{key}:");
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines
        .iter()
        .position(|line| *line == header || line.starts_with(&format!("{header} ")))
        .unwrap_or_else(|| panic!("missing top-level {key}"));
    let mut end = lines.len();
    for (offset, line) in lines[start + 1..].iter().enumerate() {
        if line.is_empty() || line.starts_with('#') || line.starts_with([' ', '\t']) {
            continue;
        }
        end = start + 1 + offset;
        break;
    }
    lines[start..end].join("\n")
}

fn block_from_key(section: &str, key: &str) -> Option<String> {
    let lines: Vec<&str> = section.lines().collect();
    let exact = format!("{key}:");
    let inline = format!("{key}: ");
    let index = lines.iter().position(|line| {
        let trimmed = line.trim();
        trimmed == exact || trimmed.starts_with(&inline)
    })?;
    let indent = leading_indent(lines[index]);
    let mut kept = vec![lines[index]];
    for line in &lines[index + 1..] {
        if line.trim().is_empty() || line.trim().starts_with('#') {
            kept.push(line);
            continue;
        }
        if leading_indent(line) <= indent {
            break;
        }
        kept.push(line);
    }
    Some(kept.join("\n"))
}

fn list_under(section: &str, key: &str) -> Option<Vec<String>> {
    let block = block_from_key(section, key)?;
    let mut lines = block.lines();
    let header = lines.next()?;
    let inline = header
        .trim()
        .strip_prefix(&format!("{key}:"))
        .unwrap_or("")
        .trim();
    if let Some(items) = bracket_items(inline) {
        return Some(items);
    }
    if !inline.is_empty() {
        return Some(vec![unquote(strip_comment(inline)).to_string()]);
    }
    let mut items = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(item) = trimmed.strip_prefix("- ") else {
            continue;
        };
        items.push(unquote(strip_comment(item).trim()).to_string());
    }
    Some(items)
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

fn permission_entries(section: &str) -> Vec<(String, String)> {
    section
        .lines()
        .skip(1)
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let (key, value) = trimmed.split_once(':')?;
            Some((
                key.to_string(),
                unquote(strip_comment(value).trim()).to_string(),
            ))
        })
        .collect()
}

fn concurrency_group(section: &str) -> String {
    let mut lines = section.lines();
    let header = lines.next().unwrap_or("");
    let inline = header
        .trim()
        .strip_prefix("concurrency:")
        .unwrap_or("")
        .trim();
    if !inline.is_empty() {
        return unquote(strip_comment(inline)).to_string();
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("group:") {
            return unquote(strip_comment(rest).trim()).to_string();
        }
    }
    String::new()
}

fn child_blocks(section: &str) -> Vec<String> {
    let lines: Vec<&str> = section.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let mut child_indent = None;
    let mut start = 1;
    for (offset, line) in lines.iter().enumerate().skip(1) {
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        child_indent = Some(leading_indent(line));
        start = offset;
        break;
    }
    let Some(child_indent) = child_indent else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in &lines[start..] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            if let Some(buf) = current.as_mut() {
                buf.push(*line);
            }
            continue;
        }
        let indent = leading_indent(line);
        if indent < child_indent {
            break;
        }
        if indent == child_indent {
            if let Some(buf) = current.take() {
                blocks.push(buf.join("\n"));
            }
            current = Some(vec![*line]);
            continue;
        }
        if let Some(buf) = current.as_mut() {
            buf.push(*line);
        }
    }
    if let Some(buf) = current {
        blocks.push(buf.join("\n"));
    }
    blocks
}

fn direct_child_indent(block: &str) -> Option<usize> {
    let mut lines = block.lines();
    let parent = leading_indent(lines.next()?);
    for line in lines {
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        let indent = leading_indent(line);
        if indent <= parent {
            return None;
        }
        return Some(indent);
    }
    None
}

fn direct_child_value(block: &str, key: &str) -> Option<String> {
    let child_indent = direct_child_indent(block)?;
    let prefix = format!("{key}:");
    for line in block.lines() {
        if leading_indent(line) != child_indent {
            continue;
        }
        let Some(rest) = line.trim().strip_prefix(&prefix) else {
            continue;
        };
        return Some(unquote(strip_comment(rest).trim()).to_string());
    }
    None
}

fn environment_name(job: &str) -> String {
    let Some(child_indent) = direct_child_indent(job) else {
        return String::new();
    };
    let lines: Vec<&str> = job.lines().collect();
    let Some(index) = lines.iter().position(|line| {
        leading_indent(line) == child_indent && line.trim().starts_with("environment:")
    }) else {
        return String::new();
    };
    let inline = lines[index]
        .trim()
        .strip_prefix("environment:")
        .unwrap_or("")
        .trim();
    if !inline.is_empty() {
        return unquote(strip_comment(inline)).to_string();
    }
    let indent = leading_indent(lines[index]);
    for line in &lines[index + 1..] {
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        if leading_indent(line) <= indent {
            break;
        }
        if let Some(rest) = line.trim().strip_prefix("name:") {
            return unquote(strip_comment(rest).trim()).to_string();
        }
    }
    String::new()
}

fn workflow_steps(yaml: &str) -> Vec<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let steps_at = lines
        .iter()
        .position(|line| line.trim() == "steps:")
        .expect("workflow has no steps:");
    let mut step_indent = None;
    for line in &lines[steps_at + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        assert!(
            trimmed.starts_with("- "),
            "the first step is not a sequence item: {line:?}"
        );
        step_indent = Some(line.len() - trimmed.len());
        break;
    }
    let step_indent = step_indent.expect("workflow has no steps");
    let dash = format!("{}- ", " ".repeat(step_indent));
    let mut steps = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in &lines[steps_at + 1..] {
        if line.starts_with(&dash) {
            if let Some(buf) = current.take() {
                steps.push(buf.join("\n"));
            }
            current = Some(vec![*line]);
            continue;
        }
        let Some(buf) = current.as_mut() else {
            continue;
        };
        if !line.is_empty() {
            let indent = line.len() - line.trim_start().len();
            if indent < step_indent && !line.trim().starts_with('#') {
                break;
            }
        }
        buf.push(line);
    }
    if let Some(buf) = current {
        steps.push(buf.join("\n"));
    }
    assert!(!steps.is_empty(), "workflow has no steps");
    steps
}

fn step_with(steps: &[String], needle: &str) -> String {
    steps
        .iter()
        .find(|step| step.contains(needle))
        .unwrap_or_else(|| panic!("no step contains {needle:?}"))
        .clone()
}

fn mapping_value(block: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix(&prefix) else {
            continue;
        };
        return Some(unquote(strip_comment(rest).trim()).to_string());
    }
    None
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
