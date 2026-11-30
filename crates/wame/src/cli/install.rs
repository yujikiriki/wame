//! Register the stdio server with Claude Desktop, Claude Code, a launch agent, and a login item.
//!
//! `WAME_TEST`, when set, skips `launchctl`.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::map::Entry;
use serde_json::{Map, Value};

use super::config::{Audit, Config, Index, Limits, Scope, Source, Stats};
use super::paths;

pub struct Args {
    pub claude_desktop: bool,
    pub claude_code: bool,
    pub launch_agent: bool,
    pub login_item: bool,
    pub yes: bool,
}

const NOTICE: &str = "Message text that Claude reads through this tool is sent to \
the model provider as part of your conversation. Excluded chats are never sent.";

const PROMPT: &str = "Continue? [y/N]";

const RESTART: &str = "Claude must be restarted.";

const LAUNCH_AGENT_LABEL: &str = "dev.wame.sync";

const LOGIN_ITEM_LABEL: &str = "dev.wame.tray";

const LAUNCH_AGENT_INTERVAL: i64 = 900;

const NEW_PLIST_MODE: u32 = 0o600;

pub fn claude_registration_command(exe: &str) -> String {
    format!("claude mcp add whatsapp -- {} serve", shell_quote(exe))
}

fn shell_quote(text: &str) -> String {
    if is_bare_shell_word(text) {
        return text.to_string();
    }
    let mut quoted = String::from("'");
    for ch in text.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

fn is_bare_shell_word(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '/' | '.' | '_' | '-' | '+' | ':' | '@' | ',' | '%')
        })
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let home = match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        Some(_) => anyhow::bail!("HOME is empty"),
        None => anyhow::bail!("HOME is not set"),
    };
    let load_launch_agent = std::env::var_os("WAME_TEST").is_none();
    execute(
        &home,
        &args,
        load_launch_agent,
        io::stdin().lock(),
        &mut io::stdout().lock(),
    )
}

fn execute(
    home: &Path,
    args: &Args,
    load_launch_agent: bool,
    mut stdin: impl BufRead,
    stdout: &mut impl Write,
) -> anyhow::Result<()> {
    let exe = current_exe()?;
    let app = app_bundle_of(Path::new(&exe));
    if args.login_item && app.is_none() {
        anyhow::bail!("--login-item needs wame to run from inside Wame.app");
    }

    say(stdout, NOTICE)?;
    if !args.yes {
        say(stdout, PROMPT)?;
        let mut line = String::new();
        stdin.read_line(&mut line)?;
        if line.trim_end_matches(['\r', '\n']) != "y" {
            anyhow::bail!("install was not confirmed");
        }
    }

    say(stdout, &write_default_config(home)?)?;
    let desktop = args.claude_desktop || !args.claude_code;
    let code = args.claude_code || !args.claude_desktop;
    if desktop {
        say(stdout, &install_desktop(home, &exe)?)?;
    }
    if code {
        let note = install_claude_code(&exe, stdout)?;
        say(stdout, &note)?;
    }
    if args.launch_agent {
        install_launch_agent(home, &exe, load_launch_agent, stdout)?;
    }
    if args.login_item {
        let app = app.expect("login item was refused when wame is outside an app");
        install_login_item(home, &app, load_launch_agent, stdout)?;
    }
    say(stdout, RESTART)?;
    Ok(())
}

fn say(stdout: &mut impl Write, line: &str) -> io::Result<()> {
    writeln!(stdout, "{line}")?;
    stdout.flush()
}

fn current_exe() -> anyhow::Result<String> {
    let path = fs::canonicalize(std::env::current_exe()?)?;
    if !path.is_absolute() {
        anyhow::bail!("wame path is not absolute");
    }
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("wame path is not UTF-8"))
}

pub(crate) fn app_bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()?.as_encoded_bytes() != b"MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()?.as_encoded_bytes() != b"Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    let name = bundle.file_name()?.as_encoded_bytes();
    if name.ends_with(b".app") && name.len() > b".app".len() {
        Some(bundle.to_path_buf())
    } else {
        None
    }
}

fn write_default_config(home: &Path) -> anyhow::Result<String> {
    let dir = paths::create_app_dir_in(home)?;
    let path = dir.join("config.toml");
    if path.exists() {
        return Ok(format!("Kept existing config {}", path.display()));
    }
    let config = Config {
        source: Source::default(),
        index: Index::default(),
        scope: Scope::default(),
        limits: Limits::default(),
        stats: Stats::default(),
        audit: Audit::default(),
    };
    let mut text = toml::to_string(&config)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let mut file = paths::create_file(&path)?;
    file.write_all(text.as_bytes())?;
    file.flush()?;
    Ok(format!("Wrote default config {}", path.display()))
}

pub(crate) fn desktop_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("Claude")
        .join("claude_desktop_config.json")
}

fn install_desktop(home: &Path, exe: &str) -> anyhow::Result<String> {
    let path = desktop_path(home);
    match fs::read(&path) {
        Ok(original) => {
            let updated = merge_desktop(&original, exe).map_err(|err| {
                anyhow::anyhow!(
                    "{err} Claude Desktop config at {} was left unchanged. Fix the file, then run wame install again.",
                    path.display()
                )
            })?;
            let mode = fs::metadata(&path)?.permissions().mode() & 0o777;
            let backup = unique_backup_path(&path, unix_secs()?)?;
            fs::copy(&path, &backup)?;
            let mut permissions = fs::metadata(&backup)?.permissions();
            permissions.set_mode(mode);
            fs::set_permissions(&backup, permissions)?;
            atomic_write(&path, &updated, Some(mode))?;
            Ok(format!(
                "Backed up Claude Desktop config to {} and updated {}",
                backup.display(),
                path.display()
            ))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let updated = merge_desktop(b"{}", exe)?;
            atomic_write(&path, &updated, None)?;
            Ok(format!("Created Claude Desktop config {}", path.display()))
        }
        Err(err) => Err(err.into()),
    }
}

pub(crate) fn unique_backup_path(path: &Path, stamp: u64) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "claude_desktop_config.json".to_string());
    let primary = path.with_file_name(format!("{name}.bak-{stamp}"));
    if !occupied(&primary) {
        return Ok(primary);
    }
    for index in 1u32..10_000 {
        let candidate = path.with_file_name(format!("{name}.bak-{stamp}-{index}"));
        if !occupied(&candidate) {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free backup name for {}", path.display()),
    ))
}

fn occupied(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub(crate) fn follow_config_file(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(path),
        Ok(_) => Ok(path.to_path_buf()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(err) => Err(err),
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    let dest = follow_config_file(path)?;
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no directory"))?;
    let file_name = dest
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = parent.join(tmp_name);
    if let Err(err) = write_tmp(&tmp, bytes, mode) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn write_tmp(tmp: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp)?;
    if let Some(mode) = mode {
        let mut permissions = file.metadata()?.permissions();
        permissions.set_mode(mode);
        file.set_permissions(permissions)?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn unix_secs() -> anyhow::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| anyhow::anyhow!("system clock is before the unix epoch"))
}

fn merge_desktop(original: &[u8], exe: &str) -> anyhow::Result<Vec<u8>> {
    let mut value: Value = serde_json::from_slice(original)
        .map_err(|_| anyhow::anyhow!("Claude Desktop config is not valid JSON."))?;
    let Some(root) = value.as_object_mut() else {
        anyhow::bail!("Claude Desktop config must be a JSON object.");
    };
    match root.entry("mcpServers") {
        Entry::Vacant(slot) => {
            let mut servers = Map::new();
            servers.insert("whatsapp".to_string(), server_entry(exe));
            slot.insert(Value::Object(servers));
        }
        Entry::Occupied(mut slot) => {
            let Some(servers) = slot.get_mut().as_object_mut() else {
                anyhow::bail!("Claude Desktop config mcpServers must be a JSON object.");
            };
            servers.insert("whatsapp".to_string(), server_entry(exe));
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn server_entry(exe: &str) -> Value {
    serde_json::json!({
        "command": exe,
        "args": ["serve"],
    })
}

fn install_claude_code(exe: &str, stdout: &mut impl Write) -> anyhow::Result<String> {
    let line = claude_registration_command(exe);
    if let Some(claude) = find_on_path("claude") {
        let status = Command::new(claude)
            .args(["mcp", "add", "whatsapp", "--", exe, "serve"])
            .status()?;
        if !status.success() {
            match status.code() {
                Some(code) => anyhow::bail!("claude mcp add failed with status {code}"),
                None => anyhow::bail!("claude mcp add failed with {status}"),
            }
        }
        return Ok(format!("Ran {line}"));
    }
    say(stdout, &line)?;
    Ok("Claude Code is not on PATH; printed the registration command.".to_string())
}

pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

pub(crate) fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join("dev.wame.sync.plist")
}

fn install_launch_agent(
    home: &Path,
    exe: &str,
    load: bool,
    stdout: &mut impl Write,
) -> anyhow::Result<()> {
    let path = launch_agent_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mode = match fs::metadata(&path) {
        Ok(metadata) => metadata.permissions().mode() & 0o777,
        Err(err) if err.kind() == io::ErrorKind::NotFound => NEW_PLIST_MODE,
        Err(err) => return Err(err.into()),
    };
    atomic_write(&path, &launch_agent_bytes(exe)?, Some(mode))?;
    say(stdout, &format!("Wrote launch agent {}", path.display()))?;
    if load {
        load_launch_agent(&path, LAUNCH_AGENT_LABEL)?;
        say(
            stdout,
            &format!(
                "Loaded launch agent with launchctl bootstrap gui/{} {}",
                current_uid(),
                path.display()
            ),
        )?;
    } else {
        say(
            stdout,
            "Skipped launchctl (WAME_TEST is set); the agent is not loaded.",
        )?;
    }
    Ok(())
}

fn launch_agent_bytes(exe: &str) -> anyhow::Result<Vec<u8>> {
    let arguments = match app_bundle_of(Path::new(exe)) {
        Some(app) => {
            let app = app
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("app path is not UTF-8"))?;
            vec![
                "/usr/bin/open".to_string(),
                "-n".to_string(),
                "-g".to_string(),
                app.to_string(),
                "--args".to_string(),
                "--sync-once".to_string(),
            ]
        }
        None => vec![exe.to_string(), "sync".to_string()],
    };
    let mut root = plist::Dictionary::new();
    root.insert(
        "Label".to_string(),
        plist::Value::String(LAUNCH_AGENT_LABEL.to_string()),
    );
    root.insert(
        "ProgramArguments".to_string(),
        plist::Value::Array(arguments.into_iter().map(plist::Value::String).collect()),
    );
    root.insert(
        "StartInterval".to_string(),
        plist::Value::Integer(LAUNCH_AGENT_INTERVAL.into()),
    );
    let mut bytes = Vec::new();
    plist::Value::Dictionary(root)
        .to_writer_xml(&mut bytes)
        .map_err(|err| anyhow::anyhow!("could not encode the launch agent plist: {err}"))?;
    Ok(bytes)
}

pub(crate) fn load_launch_agent(path: &Path, label: &str) -> anyhow::Result<()> {
    let uid = current_uid();
    let _ = Command::new("launchctl")
        .arg("bootout")
        .arg(format!("gui/{uid}/{label}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let status = Command::new("launchctl")
        .arg("bootstrap")
        .arg(format!("gui/{uid}"))
        .arg(path)
        .status()?;
    if status.success() {
        return Ok(());
    }
    match status.code() {
        Some(code) => anyhow::bail!("launchctl bootstrap gui/{uid} failed with status {code}"),
        None => anyhow::bail!("launchctl bootstrap gui/{uid} failed with {status}"),
    }
}

pub(crate) fn current_uid() -> u32 {
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    getuid()
}

fn login_item_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join("dev.wame.tray.plist")
}

fn install_login_item(
    home: &Path,
    app: &Path,
    load: bool,
    stdout: &mut impl Write,
) -> anyhow::Result<()> {
    let path = login_item_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mode = match fs::metadata(&path) {
        Ok(metadata) => metadata.permissions().mode() & 0o777,
        Err(err) if err.kind() == io::ErrorKind::NotFound => NEW_PLIST_MODE,
        Err(err) => return Err(err.into()),
    };
    let app = app
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("app path is not UTF-8"))?;
    atomic_write(&path, &login_item_bytes(app)?, Some(mode))?;
    say(stdout, &format!("Login item: {}", path.display()))?;
    if load {
        load_launch_agent(&path, LOGIN_ITEM_LABEL)?;
    } else {
        say(
            stdout,
            "Skipped launchctl (WAME_TEST is set); the agent is not loaded.",
        )?;
    }
    Ok(())
}

fn login_item_bytes(app: &str) -> anyhow::Result<Vec<u8>> {
    let mut root = plist::Dictionary::new();
    root.insert(
        "Label".to_string(),
        plist::Value::String(LOGIN_ITEM_LABEL.to_string()),
    );
    root.insert(
        "ProgramArguments".to_string(),
        plist::Value::Array(vec![
            plist::Value::String("/usr/bin/open".to_string()),
            plist::Value::String("-n".to_string()),
            plist::Value::String("-g".to_string()),
            plist::Value::String(app.to_string()),
        ]),
    );
    root.insert("RunAtLoad".to_string(), plist::Value::Boolean(true));
    root.insert(
        "LimitLoadToSessionType".to_string(),
        plist::Value::String("Aqua".to_string()),
    );
    root.insert(
        "AssociatedBundleIdentifiers".to_string(),
        plist::Value::Array(vec![plist::Value::String(LOGIN_ITEM_LABEL.to_string())]),
    );
    let mut bytes = Vec::new();
    plist::Value::Dictionary(root)
        .to_writer_xml(&mut bytes)
        .map_err(|err| anyhow::anyhow!("could not encode the login item plist: {err}"))?;
    Ok(bytes)
}
