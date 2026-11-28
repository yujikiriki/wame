//! `wa-mcp serve`: build limits and the audit handle from config, then run MCP.
//!
//! Stdout is reserved for protocol frames. This command prints nothing.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use super::config::Config;
use super::paths;
use crate::mcp::Startup;
use crate::mcp::page::Limits;
use crate::mcp::server::Server;
use crate::source::locate;

pub struct Args;

pub fn run(_args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    execute(&home)
}

fn execute(home: &Path) -> anyhow::Result<()> {
    let config = load_config(home)?;
    paths::create_app_dir_in(home)?;
    let dir = paths::app_dir_in(home);
    let audit = open_audit(&dir.join("audit.jsonl"), config.audit.enabled)?;
    let limits = Limits {
        max_messages_per_call: config.limits.max_messages_per_call,
        max_chars_per_call: config.limits.max_chars_per_call,
    };
    let server = Server::new(
        dir.join("index.db"),
        limits,
        audit,
        config.audit.hash_queries,
    )
    .with_starter_gap_hours(config.stats.starter_gap_hours);
    let source_path = config.source.path.as_deref().map(Path::new);
    let startup = Startup {
        stale_after_minutes: config.index.stale_after_minutes,
        source_readable: source_readable(home, source_path),
    };
    crate::mcp::serve(server, startup)
}

/// True when `locate` finds a database and one byte can be read from it.
///
/// The check does not open the file with SQLite.
fn source_readable(home: &Path, source_path: Option<&Path>) -> bool {
    let located = match locate::locate_in(home, source_path) {
        Ok(located) => located,
        Err(_) => return false,
    };
    let mut file = match fs::File::open(&located.chat_storage) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut byte = [0_u8; 1];
    file.read(&mut byte).is_ok()
}

/// Creates `audit.jsonl` at mode `0600`.
///
/// The handle the server writes is opened with append, so a write from another
/// `serve` process is not overwritten. When audit is disabled the file is still
/// created, and tool calls write to a discard handle so no line is added.
fn open_audit(path: &Path, enabled: bool) -> anyhow::Result<File> {
    drop(paths::create_file(path)?);
    if !enabled {
        return Ok(OpenOptions::new().write(true).open("/dev/null")?);
    }
    Ok(OpenOptions::new().append(true).open(path)?)
}

fn load_config(home: &Path) -> anyhow::Result<Config> {
    let path = paths::app_dir_in(home).join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => Config::from_toml(&text)
            .map_err(|err| anyhow::anyhow!("invalid config {}: {err}", path.display())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Config::from_toml("")?),
        Err(err) => Err(err.into()),
    }
}
