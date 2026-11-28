//! Shared index-file checks for the commands that read `index.db`.
//!
//! A missing path, a missing file, or a zero-length file has not been built.
//! Any other failure names an unreadable index, with filesystem paths removed
//! from the detail.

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
    let path =
        paths::index_path().map_err(|err| anyhow::anyhow!("{}", unreadable(&err.to_string())))?;
    if index_missing(&path)? {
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

fn index_missing(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(!meta.is_file() || meta.len() == 0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => bail!("{}", unreadable(&err.to_string())),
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
