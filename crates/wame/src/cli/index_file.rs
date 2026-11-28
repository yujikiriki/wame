//! Shared index-file checks for the commands that read `index.db`.
//!
//! A missing path, a missing file, or a zero-length file has not been built.
//! Any other failure is unreadable. [`built_index_path`] reports it with
//! [`unreadable`]; [`built_index_path_with`] lets the caller choose that text.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::paths;

/// Path of a built `index.db`.
///
/// `paths::index_path` failures and a non-NotFound metadata failure use
/// [`unreadable`]. A missing or empty file has not been built.
pub(crate) fn built_index_path() -> Result<PathBuf> {
    built_index_path_with(unreadable)
}

/// [`built_index_path`], with `report` choosing the text of an unreadable index.
///
/// `report` receives the detail of a `paths::index_path` failure and of a
/// non-NotFound metadata failure. A missing or empty file has not been built.
pub(crate) fn built_index_path_with(report: fn(&str) -> String) -> Result<PathBuf> {
    let path =
        paths::index_path().map_err(|err| anyhow::anyhow!("{}", report(&err.to_string())))?;
    if index_missing(&path, report)? {
        bail!("The index has not been built yet. Run: wame sync");
    }
    Ok(path)
}

/// `The index is unreadable (<detail>). Run: wame sync --full`, paths removed.
pub(crate) fn unreadable(detail: &str) -> String {
    format!(
        "The index is unreadable ({}). Run: wame sync --full",
        strip_paths(detail)
    )
}

fn index_missing(path: &Path, report: fn(&str) -> String) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(!meta.is_file() || meta.len() == 0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => bail!("{}", report(&err.to_string())),
    }
}

fn strip_paths(detail: &str) -> String {
    let mut kept = Vec::new();
    for word in detail.split_whitespace() {
        let bare = word
            .trim_matches(|ch: char| matches!(ch, ':' | ',' | ';' | '(' | ')' | '"' | '\'' | '.'));
        if bare.contains('/') || bare.contains('\\') {
            continue;
        }
        if !word.is_empty() {
            kept.push(word);
        }
    }
    kept.join(" ")
}
