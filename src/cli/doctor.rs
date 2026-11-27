//! Health checks for the WhatsApp database and the local index.
//!
//! `WA_MCP_TEST`, when set, skips launching the Full Disk Access settings pane.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use super::config::Config;
use super::paths;
use crate::index;
use crate::source::locate::{self, LocateError};
use crate::source::{schema, snapshot};

const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

pub struct Args;

pub fn run(_args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    let open_settings = std::env::var_os("WA_MCP_TEST").is_none();
    execute(&home, open_settings)
}

fn execute(home: &Path, open_settings: bool) -> anyhow::Result<()> {
    let config = match load_config(home) {
        Ok(config) => config,
        Err(err) => {
            fail_invalid_config(home, &err);
            anyhow::bail!("doctor: required checks failed");
        }
    };
    let source_path = config.source.path.as_deref().map(Path::new);
    let discovery = discover(home, source_path);
    let mut required_ok = true;

    match &discovery {
        Discovery::Found(path) => emit("database", true, &path.display().to_string()),
        Discovery::Absent(detail) | Discovery::Denied(detail) => {
            emit("database", false, detail);
            required_ok = false;
        }
    }

    let readable = match &discovery {
        Discovery::Found(path) => match plain_read(path) {
            Ok(()) => Readable::Yes,
            Err(err) if err.kind() == ErrorKind::PermissionDenied => Readable::Denied,
            Err(err) => Readable::Failed(err.to_string()),
        },
        Discovery::Denied(_) => Readable::Denied,
        Discovery::Absent(_) => Readable::Failed("database was not found".to_string()),
    };
    match &readable {
        Readable::Yes => emit("readable", true, ""),
        Readable::Denied => {
            emit("readable", false, &full_disk_access_fix());
            if open_settings {
                launch_settings();
            }
            required_ok = false;
        }
        Readable::Failed(detail) => {
            emit("readable", false, detail);
            required_ok = false;
        }
    }

    let (layout_ok, layout_detail, warnings) = match (&discovery, &readable) {
        (Discovery::Found(path), Readable::Yes) => check_layout(home, path),
        (_, Readable::Denied) => (false, "database is not readable".to_string(), Vec::new()),
        _ => (false, "database was not found".to_string(), Vec::new()),
    };
    emit(
        "layout",
        layout_ok,
        if layout_ok { "" } else { &layout_detail },
    );
    if !layout_ok {
        required_ok = false;
    }
    for warning in &warnings {
        println!("warning: {warning}");
    }

    let (index_ok, index_detail) = check_index(home);
    emit("index", index_ok, &index_detail);
    if !index_ok {
        required_ok = false;
    }

    if required_ok {
        Ok(())
    } else {
        anyhow::bail!("doctor: required checks failed")
    }
}

enum Discovery {
    Found(PathBuf),
    Absent(String),
    Denied(String),
}

enum Readable {
    Yes,
    Denied,
    Failed(String),
}

fn load_config(home: &Path) -> anyhow::Result<Config> {
    let path = paths::app_dir_in(home).join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => Config::from_toml(&text).map_err(Into::into),
        Err(err) if err.kind() == ErrorKind::NotFound => Config::from_toml("").map_err(Into::into),
        Err(err) => Err(err.into()),
    }
}

fn fail_invalid_config(home: &Path, err: &anyhow::Error) {
    let path = paths::app_dir_in(home).join("config.toml");
    emit(
        "database",
        false,
        &format!(
            "config.toml is invalid: {err}. Fix or remove {}",
            path.display()
        ),
    );
    for name in ["readable", "layout", "index"] {
        emit(name, false, "config.toml is invalid");
    }
}

fn discover(home: &Path, source_path: Option<&Path>) -> Discovery {
    match locate::locate_in(home, source_path) {
        Ok(located) => Discovery::Found(located.chat_storage),
        Err(LocateError::NotFound { tried }) => Discovery::Absent(format!(
            "WhatsApp database not found; set source.path. Locations tried: {}",
            join_paths(&tried)
        )),
        Err(LocateError::OverrideMissing { path }) => Discovery::Absent(format!(
            "source.path is not a file: {}. Set source.path to ChatStorage.sqlite.",
            path.display()
        )),
        Err(LocateError::AccessDenied { tried, .. }) => Discovery::Denied(format!(
            "WhatsApp database not readable; set source.path. Locations tried: {}",
            join_paths(&tried)
        )),
        Err(LocateError::Io { path, source }) => {
            Discovery::Absent(format!("{}: {source}", path.display()))
        }
        Err(LocateError::Home(err)) => Discovery::Absent(err.to_string()),
    }
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

fn plain_read(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut buf = [0u8; 16];
    loop {
        match file.read(&mut buf) {
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn full_disk_access_fix() -> String {
    format!(
        "Full Disk Access denied. Grant it to the terminal app that launched wa-mcp: System Settings → Privacy & Security → Full Disk Access ({SETTINGS_URL})"
    )
}

fn launch_settings() {
    let _ = Command::new("open").arg(SETTINGS_URL).status();
}

fn check_layout(home: &Path, database: &Path) -> (bool, String, Vec<String>) {
    let app = match paths::create_app_dir_in(home) {
        Ok(dir) => dir,
        Err(err) => {
            return (
                false,
                format!("cannot create the app directory: {err}"),
                Vec::new(),
            );
        }
    };
    let snapshot = match snapshot::take(database, &app) {
        Ok(snapshot) => snapshot,
        Err(err) => return (false, err.to_string(), Vec::new()),
    };
    match schema::check(snapshot.connection()) {
        Ok(missing) => {
            let warnings = missing
                .iter()
                .map(|column| schema::warning(column))
                .collect();
            (true, String::new(), warnings)
        }
        Err(err) => (
            false,
            format!("{err}. The database layout is not a known version."),
            Vec::new(),
        ),
    }
}

fn check_index(home: &Path) -> (bool, String) {
    let path = paths::app_dir_in(home).join("index.db");
    if !path.is_file() {
        return (false, "index is missing; run `wa-mcp sync`".to_string());
    }
    let conn = match index::open_read_only(&path) {
        Ok(conn) => conn,
        Err(err) => return (false, err.to_string()),
    };
    if let Err(detail) = pragma_quick_check(&conn) {
        return (
            false,
            format!("PRAGMA quick_check failed: {detail}; run `wa-mcp sync --full`"),
        );
    }
    match index_age(&conn) {
        Ok(age) => (true, age),
        Err(err) => (false, err),
    }
}

fn pragma_quick_check(conn: &Connection) -> Result<(), String> {
    let mut stmt = conn
        .prepare("PRAGMA quick_check")
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|err| err.to_string())?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|err| err.to_string())?);
    }
    if messages.len() == 1 && messages[0] == "ok" {
        Ok(())
    } else if messages.is_empty() {
        Err("PRAGMA quick_check returned no rows".to_string())
    } else {
        Err(messages.join("; "))
    }
}

fn index_age(conn: &Connection) -> Result<String, String> {
    match conn.query_row(
        "SELECT value FROM meta WHERE key = 'last_sync_unix'",
        [],
        |row| row.get::<_, String>(0),
    ) {
        Ok(value) => match value.parse::<i64>() {
            Ok(synced) => Ok(format!("age {}", format_age(synced))),
            Err(_) => Err(format!(
                "last_sync_unix is not an integer ({value}); run `wa-mcp sync`"
            )),
        },
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok("age never synced".to_string()),
        Err(err) => Err(format!("{err}; run `wa-mcp sync`")),
    }
}

fn format_age(synced_unix: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    let secs = now.saturating_sub(synced_unix).max(0);
    format!("{secs}s")
}

fn emit(name: &str, passed: bool, detail: &str) {
    let detail = detail.replace(['\n', '\r'], "; ");
    if passed {
        if detail.is_empty() {
            println!("{name}: ok");
        } else {
            println!("{name}: ok {detail}");
        }
    } else {
        println!("{name}: FAIL {detail}");
    }
}
