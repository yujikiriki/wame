//! `wame status [--json]`.
//!
//! Reads the index and prints it. A missing or zero-length `index.db` has not
//! been built. `--json` is one `SyncStatus` object, without server runtime warnings.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, bail};

use super::paths;
use crate::mcp::server::sync_status;
use crate::mcp::types::{SyncStatus, Timestamp};

pub struct Args {
    pub json: bool,
}

pub fn run(args: Args) -> Result<()> {
    let path =
        paths::index_path().map_err(|err| anyhow::anyhow!("{}", unreadable(&err.to_string())))?;
    if index_missing(&path)? {
        bail!("The index has not been built yet. Run: wame sync");
    }
    let status = match sync_status(&path) {
        Ok(status) => status,
        Err(msg) => bail!("{msg}"),
    };
    let mut stdout = io::stdout().lock();
    if args.json {
        let text = serde_json::to_string(&status).map_err(|err| anyhow::anyhow!("{err}"))?;
        writeln!(stdout, "{text}")?;
    } else {
        write_human(&mut stdout, &status)?;
    }
    Ok(())
}

fn write_human(stdout: &mut impl Write, status: &SyncStatus) -> Result<()> {
    let age = format_age(status.index_age_seconds);
    writeln!(
        stdout,
        "last sync: {} ({age})",
        display_time(status.last_sync_at.as_ref())
    )?;
    writeln!(
        stdout,
        "newest message: {}",
        display_time(status.newest_message_at.as_ref())
    )?;
    writeln!(
        stdout,
        "oldest message: {}",
        display_time(status.oldest_message_at.as_ref())
    )?;
    writeln!(stdout, "chats: {}", status.chats)?;
    writeln!(stdout, "messages: {}", status.messages)?;
    for warning in &status.warnings {
        writeln!(stdout, "warning: {warning}")?;
    }
    Ok(())
}

fn display_time(ts: Option<&Timestamp>) -> &str {
    ts.map(|stamp| stamp.0.as_str()).unwrap_or("-")
}

/// `< 60 s` → "just now"; `< 3600` → "N min ago"; `< 86400` → "N h ago"; else "N d ago".
fn format_age(secs: i64) -> String {
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3_600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3_600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

fn index_missing(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(!meta.is_file() || meta.len() == 0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(err) => bail!("{}", unreadable(&err.to_string())),
    }
}

fn unreadable(detail: &str) -> String {
    format!(
        "The index is unreadable ({}). Run: wame sync --full",
        strip_paths(detail)
    )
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

#[cfg(test)]
mod tests {
    use super::format_age;

    #[test]
    fn age_bucket_boundaries() {
        let cases = [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3_599, "59 min ago"),
            (3_600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 d ago"),
            (172_800, "2 d ago"),
        ];
        for (secs, want) in cases {
            assert_eq!(format_age(secs), want, "{secs} s");
        }
    }
}
