//! Remove the Claude registration, launch agents, and menu-bar app.
//!
//! `WAME_TEST`, when set, skips `launchctl` and `pkill` and prints each skipped
//! command line.

use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::install::{
    atomic_write, current_uid, desktop_path, find_on_path, launch_agent_path, unique_backup_path,
    unix_secs,
};
use super::paths;
use super::purge::{acquire_lock, ensure_real_app_dir};

pub struct Args {
    pub purge: bool,
    pub yes: bool,
}

const PLAN: &str = "Will remove the Claude Desktop whatsapp entry, the Claude Code \
registration, the background sync, the login item, and the menu-bar app.";

const PROMPT: &str = "Continue? [y/N]";

const RESTART: &str = "Claude must be restarted.";

const NOTHING: &str = "Claude Desktop: nothing to remove";

const CLAUDE_REMOVE: &str = "claude mcp remove whatsapp";

const SYNC_LABEL: &str = "dev.wame.sync";

const TRAY_LABEL: &str = "dev.wame.tray";

pub fn run(args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    let test_mode = std::env::var_os("WAME_TEST").is_some();
    execute(
        &home,
        &args,
        test_mode,
        io::stdin().lock(),
        &mut io::stdout().lock(),
    )
}

fn execute(
    home: &Path,
    args: &Args,
    test_mode: bool,
    mut stdin: impl BufRead,
    stdout: &mut impl Write,
) -> anyhow::Result<()> {
    let app = paths::app_dir_in(home);
    say(stdout, PLAN)?;
    if args.purge {
        say(
            stdout,
            &format!("Will remove the app dir {}.", app.display()),
        )?;
    }
    if !args.yes {
        say(stdout, PROMPT)?;
        let mut line = String::new();
        stdin.read_line(&mut line)?;
        if line.trim_end_matches(['\r', '\n']) != "y" {
            anyhow::bail!("uninstall was not confirmed");
        }
    }

    let mut failures = Vec::new();
    note(uninstall_desktop(home), stdout, &mut failures)?;
    note(uninstall_claude_code(), stdout, &mut failures)?;
    for (label, path) in [
        (SYNC_LABEL, launch_agent_path(home)),
        (TRAY_LABEL, tray_plist(home)),
    ] {
        if let Some(line) = bootout(label, test_mode) {
            say(stdout, &line)?;
        }
        match delete_plist(&path) {
            Ok(Some(line)) => say(stdout, &line)?,
            Ok(None) => {}
            Err(err) => failures.push(err.to_string()),
        }
    }
    note(quit_tray(test_mode), stdout, &mut failures)?;
    if args.purge {
        match remove_app_dir(&app) {
            Ok(Some(line)) => say(stdout, &line)?,
            Ok(None) => {}
            Err(err) => failures.push(err.to_string()),
        }
    } else {
        say(stdout, &format!("Kept: {}", app.display()))?;
    }
    say(stdout, RESTART)?;
    if failures.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("{}", failures.join("\n"))
    }
}

fn say(stdout: &mut impl Write, line: &str) -> io::Result<()> {
    writeln!(stdout, "{line}")?;
    stdout.flush()
}

fn note(
    result: anyhow::Result<String>,
    stdout: &mut impl Write,
    failures: &mut Vec<String>,
) -> io::Result<()> {
    match result {
        Ok(line) => say(stdout, &line),
        Err(err) => {
            failures.push(err.to_string());
            Ok(())
        }
    }
}

fn uninstall_desktop(home: &Path) -> anyhow::Result<String> {
    let path = desktop_path(home);
    let original = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(NOTHING.to_string()),
        Err(err) => return Err(err.into()),
    };
    let updated = match strip_whatsapp(&original) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(NOTHING.to_string()),
        Err(err) => {
            return Err(anyhow::anyhow!(
                "{err} {} was left unchanged.",
                path.display()
            ));
        }
    };
    let mode = fs::metadata(&path)?.permissions().mode() & 0o777;
    let backup = unique_backup_path(&path, unix_secs()?)?;
    fs::copy(&path, &backup)?;
    let mut permissions = fs::metadata(&backup)?.permissions();
    permissions.set_mode(mode);
    fs::set_permissions(&backup, permissions)?;
    atomic_write(&path, &updated, Some(mode))?;
    Ok(format!(
        "Removed Claude Desktop mcpServers.whatsapp; backup {}",
        backup.display()
    ))
}

fn strip_whatsapp(original: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
    let mut value: Value = serde_json::from_slice(original)
        .map_err(|_| anyhow::anyhow!("Claude Desktop config is not valid JSON."))?;
    let Some(root) = value.as_object_mut() else {
        anyhow::bail!("Claude Desktop config is not valid JSON.");
    };
    let Some(servers_value) = root.get_mut("mcpServers") else {
        return Ok(None);
    };
    let Some(servers) = servers_value.as_object_mut() else {
        anyhow::bail!("Claude Desktop config is not valid JSON.");
    };
    if servers.remove("whatsapp").is_none() {
        return Ok(None);
    }
    let mut bytes = serde_json::to_vec_pretty(&value)
        .map_err(|err| anyhow::anyhow!("could not write Claude Desktop config: {err}"))?;
    bytes.push(b'\n');
    Ok(Some(bytes))
}

fn uninstall_claude_code() -> anyhow::Result<String> {
    let Some(claude) = find_on_path("claude") else {
        return Ok(CLAUDE_REMOVE.to_string());
    };
    let status = Command::new(claude)
        .args(["mcp", "remove", "whatsapp"])
        .status()?;
    if status.success() {
        return Ok(format!("Ran {CLAUDE_REMOVE}"));
    }
    match status.code() {
        Some(code) => anyhow::bail!("{CLAUDE_REMOVE} failed with status {code}"),
        None => anyhow::bail!("{CLAUDE_REMOVE} failed with {status}"),
    }
}

fn tray_plist(home: &Path) -> PathBuf {
    launch_agent_path(home).with_file_name("dev.wame.tray.plist")
}

fn bootout(label: &str, test_mode: bool) -> Option<String> {
    let uid = current_uid();
    let command = format!("launchctl bootout gui/{uid}/{label}");
    if test_mode {
        return Some(format!("skipped (test): {command}"));
    }
    let _ = Command::new("launchctl")
        .arg("bootout")
        .arg(format!("gui/{uid}/{label}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    None
}

fn delete_plist(path: &Path) -> anyhow::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
        Ok(meta) if meta.is_dir() => anyhow::bail!("{} is a directory", path.display()),
        Ok(_) => {
            fs::remove_file(path)?;
            Ok(Some(format!("Removed {}", path.display())))
        }
    }
}

fn quit_tray(test_mode: bool) -> anyhow::Result<String> {
    let uid = current_uid();
    let command = format!("/usr/bin/pkill -x wame-tray -U {uid}");
    if test_mode {
        return Ok(format!("skipped (test): {command}"));
    }
    let status = Command::new("/usr/bin/pkill")
        .args(["-x", "wame-tray", "-U", &uid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() || status.code() == Some(1) {
        return Ok("Quit the menu-bar app.".to_string());
    }
    match status.code() {
        Some(code) => anyhow::bail!("{command} failed with status {code}"),
        None => anyhow::bail!("{command} failed with {status}"),
    }
}

fn remove_app_dir(app: &Path) -> anyhow::Result<Option<String>> {
    if !ensure_real_app_dir(app)? {
        return Ok(None);
    }
    // Held until the directory is gone, so a sync cannot start during removal.
    let _lock = acquire_lock(app, "uninstall --purge")?;
    fs::remove_dir_all(app)?;
    Ok(Some(format!("Removed {}", app.display())))
}
