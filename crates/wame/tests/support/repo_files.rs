//! Text helpers for repository files and GitHub Actions workflow YAML.
//!
//! Workflow checks walk lines. They do not parse YAML with a library: a `uses:`
//! value is split on `@`, and `permissions:` counts only as a top-level key or
//! as a direct child of a job.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Workspace root. The `wame` package manifest is `crates/wame/Cargo.toml`.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|err| panic!("repo root: {err}"))
}

/// Reads a UTF-8 file relative to [`repo_root`].
///
/// `rel` must not be absolute and must not contain `..`.
pub fn read_repo_file(rel: &str) -> String {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        panic!("read_repo_file: path must stay inside the repository: {rel}");
    }
    let path = repo_root().join(rel_path);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

/// `(line number, action, git ref)` for each `uses:` key, in source order.
///
/// Line numbers start at 1. The ref is the text after the first `@`, with a
/// trailing `# comment` removed. Local (`./`, `$/`) and Docker references have
/// an empty ref.
pub fn uses_lines(yaml: &str) -> Vec<(usize, String, String)> {
    structural_lines(yaml)
        .into_iter()
        .filter(|line| line.key == "uses")
        .map(|line| {
            let (action, git_ref) = split_action_ref(&line.value);
            (line.line_no, action, git_ref)
        })
        .collect()
}

/// True when `git_ref` is exactly 40 lowercase hexadecimal characters.
pub fn is_pinned_sha(git_ref: &str) -> bool {
    let bytes = git_ref.as_bytes();
    bytes.len() == 40
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Job ids under the top-level `jobs:` map that have no direct `permissions:` key.
///
/// Returns an empty list when a top-level `permissions:` key is present, because
/// that key applies to every job. A `permissions:` key nested under `steps` or
/// under `on:` does not count. Order is the order of the job keys in the file.
pub fn jobs_without_permissions(yaml: &str) -> Vec<String> {
    let lines = structural_lines(yaml);
    if lines
        .iter()
        .any(|line| line.indent == 0 && line.key == "permissions")
    {
        return Vec::new();
    }
    let Some(jobs_at) = lines
        .iter()
        .position(|line| line.indent == 0 && line.key == "jobs")
    else {
        return Vec::new();
    };
    let after = &lines[jobs_at + 1..];
    let end = after
        .iter()
        .position(|line| line.indent == 0)
        .unwrap_or(after.len());
    let block = &after[..end];
    let Some(job_indent) = block.iter().map(|line| line.indent).min() else {
        return Vec::new();
    };

    let mut missing = Vec::new();
    let mut index = 0;
    while index < block.len() {
        if block[index].indent != job_indent {
            index += 1;
            continue;
        }
        let body_start = index + 1;
        let body_end = block[body_start..]
            .iter()
            .position(|line| line.indent <= job_indent)
            .map(|offset| body_start + offset)
            .unwrap_or(block.len());
        let body = &block[body_start..body_end];
        let has_permissions = body
            .iter()
            .map(|line| line.indent)
            .min()
            .is_some_and(|child| {
                body.iter()
                    .any(|line| line.indent == child && line.key == "permissions")
            });
        if !has_permissions {
            missing.push(block[index].key.clone());
        }
        index = body_end;
    }
    missing
}

struct Line {
    line_no: usize,
    indent: usize,
    key: String,
    value: String,
    block: bool,
}

fn structural_lines(yaml: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut block_floor: Option<usize> = None;
    for (index, line) in yaml.lines().enumerate() {
        let line_no = index + 1;
        if let Some(floor) = block_floor {
            if line.trim().is_empty() {
                continue;
            }
            if leading_indent(line) > floor {
                continue;
            }
            block_floor = None;
        }
        let Some(parsed) = parse_line(line_no, line) else {
            continue;
        };
        if parsed.block {
            block_floor = Some(parsed.indent);
        }
        lines.push(parsed);
    }
    lines
}

fn parse_line(line_no: usize, line: &str) -> Option<Line> {
    let indent = leading_indent(line);
    let content = line[indent..].trim_end();
    if content.is_empty() || content.starts_with('#') {
        return None;
    }
    let content = content
        .strip_prefix("- ")
        .map(str::trim_start)
        .unwrap_or(content);
    if content.is_empty() || content.starts_with('#') {
        return None;
    }
    let (key, raw_value) = split_key(content)?;
    let value = unquote(strip_comment(raw_value)).trim().to_string();
    let block = is_block_header(&value);
    Some(Line {
        line_no,
        indent,
        key: key.to_string(),
        value,
        block,
    })
}

fn split_key(content: &str) -> Option<(&str, &str)> {
    if let Some(rest) = content.strip_prefix(['\'', '"']) {
        let quote = content.chars().next()?;
        let end = rest.find(quote)?;
        let key = &rest[..end];
        if key.is_empty() {
            return None;
        }
        let after = rest[end + 1..].trim_start();
        let value = after.strip_prefix(':')?.trim_start();
        return Some((key, value));
    }
    let colon = content.find(':')?;
    let key = content[..colon].trim_end();
    if key.is_empty() || key.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return None;
    }
    Some((key, content[colon + 1..].trim_start()))
}

fn strip_comment(value: &str) -> &str {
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
        Some('+' | '-') => match chars.next() {
            None => true,
            Some('1'..='9') => chars.next().is_none(),
            _ => false,
        },
        Some('1'..='9') => match chars.next() {
            None => true,
            Some('+' | '-') => chars.next().is_none(),
            _ => false,
        },
        _ => false,
    }
}

fn split_action_ref(value: &str) -> (String, String) {
    match value.split_once('@') {
        Some((action, git_ref)) => (action.to_string(), git_ref.to_string()),
        None => (value.to_string(), String::new()),
    }
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}
