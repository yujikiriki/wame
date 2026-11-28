//! `wame status [--json]`.
//!
//! Reads the index and prints it. A missing or zero-length `index.db` has not
//! been built. `--json` is one `SyncStatus` object, without server runtime warnings.

use std::io::{self, Write};

use anyhow::{Result, bail};

use super::index_file;
use crate::mcp::server::sync_status;
use crate::mcp::types::{SyncStatus, Timestamp};

pub struct Args {
    pub json: bool,
}

pub fn run(args: Args) -> Result<()> {
    // contracts/cli-status.md: an unreadable index is READ_FAILED. chats and
    // search keep index_file::unreadable through built_index_path.
    let path = index_file::built_index_path_with(|_| crate::mcp::server::READ_FAILED.to_string())?;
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
