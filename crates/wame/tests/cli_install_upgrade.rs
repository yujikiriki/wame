//! Second `wame install` over an existing setup (upgrade).
//!
//! The test binary is copied to `<tmp>/Wame.app/Contents/MacOS/wame` and run
//! twice with `--yes --launch-agent --login-item`. `HOME` is a temp directory
//! and `WAME_TEST=1`, so launchctl is not invoked. `PATH` is an empty temp
//! directory, so `claude` is not found and is not run.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use plist::Value as Plist;
use serde_json::Value;
use tempfile::TempDir;

const SYNC_LABEL: &str = "dev.wame.sync";
const TRAY_LABEL: &str = "dev.wame.tray";

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_install(exe: &Path, home: &Path, path_dir: &Path) -> Ran {
    let mut cmd = Command::new(exe);
    cmd.arg("install");
    cmd.args(["--yes", "--launch-agent", "--login-item"]);
    cmd.env("HOME", home);
    cmd.env("PATH", path_dir);
    cmd.env("WAME_TEST", "1");
    cmd.write_stdin("");
    let asserted = cmd.assert();
    let output = asserted.get_output();
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn place_app() -> (TempDir, PathBuf, PathBuf) {
    let root = TempDir::new().expect("app root");
    let exe = root.path().join("Wame.app/Contents/MacOS/wame");
    fs::create_dir_all(exe.parent().expect("MacOS")).expect("MacOS");
    fs::copy(assert_cmd::cargo::cargo_bin("wame"), &exe).expect("copy wame");
    let mut permissions = fs::metadata(&exe).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&exe, permissions).expect("chmod wame");
    let canonical = fs::canonicalize(&exe).expect("canonicalize exe");
    let app = installed_app(&canonical);
    (root, canonical, app)
}

/// `<…>/<name>.app` for a canonical `<…>/<name>.app/Contents/MacOS/<file>` path.
fn installed_app(exe: &Path) -> PathBuf {
    let macos = exe.parent().expect("MacOS dir");
    assert_eq!(
        macos.file_name().and_then(|name| name.to_str()),
        Some("MacOS")
    );
    let contents = macos.parent().expect("Contents dir");
    assert_eq!(
        contents.file_name().and_then(|name| name.to_str()),
        Some("Contents")
    );
    let app = contents.parent().expect("app dir").to_path_buf();
    let name = app
        .file_name()
        .and_then(|file_name| file_name.to_str())
        .expect("app name");
    assert!(
        name.ends_with(".app") && name.len() > ".app".len(),
        "not an app bundle: {name}"
    );
    app
}

fn config_path(home: &Path) -> PathBuf {
    home.join("Library/Application Support/wame/config.toml")
}

fn desktop_path(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Claude/claude_desktop_config.json")
}

fn sync_plist(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents/dev.wame.sync.plist")
}

fn tray_plist(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents/dev.wame.tray.plist")
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("parent");
    fs::write(path, bytes).expect("write");
}

fn original_desktop() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "user": "ada",
        "preferences": {"theme": "paper", "zoom": 1},
        "mcpServers": {
            "filesystem": {"command": "fs", "args": ["/data"]},
            "notes": {"command": "notes", "args": []},
            "whatsapp": {
                "command": "/old/wame",
                "args": ["serve"],
                "env": {"DROP": "1"}
            }
        }
    }))
    .expect("original desktop json")
}

fn is_backup_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("claude_desktop_config.json.bak-") else {
        return false;
    };
    match rest.split_once('-') {
        None => !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()),
        Some((stamp, index)) => {
            !stamp.is_empty()
                && stamp.bytes().all(|byte| byte.is_ascii_digit())
                && !index.is_empty()
                && index.bytes().all(|byte| byte.is_ascii_digit())
                && !index.contains('-')
        }
    }
}

fn backup_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("claude dir") {
        let entry = entry.expect("dir entry");
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if is_backup_name(&name) {
            names.push(name);
        }
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn string_array(value: Option<&Plist>) -> Vec<String> {
    let items = value
        .and_then(Plist::as_array)
        .unwrap_or_else(|| panic!("expected a string array, got {value:?}"));
    items
        .iter()
        .map(|item| {
            item.as_string()
                .unwrap_or_else(|| panic!("expected a string, got {item:?}"))
                .to_string()
        })
        .collect()
}

fn sorted_keys(dict: &plist::Dictionary) -> Vec<&str> {
    let mut keys: Vec<&str> = dict.keys().map(String::as_str).collect();
    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    keys
}

fn assert_sync_plist(path: &Path, app: &str) {
    let value = Plist::from_file(path).expect("sync plist");
    let dict = value
        .as_dictionary()
        .unwrap_or_else(|| panic!("sync plist root is not a dictionary: {value:?}"));
    assert_eq!(
        sorted_keys(dict),
        ["Label", "ProgramArguments", "StartInterval"]
    );
    assert_eq!(
        dict.get("Label").and_then(Plist::as_string),
        Some(SYNC_LABEL)
    );
    assert_eq!(
        string_array(dict.get("ProgramArguments")),
        [
            "/usr/bin/open".to_string(),
            "-n".to_string(),
            "-g".to_string(),
            app.to_string(),
            "--args".to_string(),
            "--sync-once".to_string(),
        ]
    );
    assert_eq!(
        dict.get("StartInterval").and_then(Plist::as_signed_integer),
        Some(900)
    );
}

fn assert_tray_plist(path: &Path, app: &str) {
    let value = Plist::from_file(path).expect("login item plist");
    let dict = value
        .as_dictionary()
        .unwrap_or_else(|| panic!("login item plist root is not a dictionary: {value:?}"));
    assert_eq!(
        sorted_keys(dict),
        [
            "AssociatedBundleIdentifiers",
            "Label",
            "LimitLoadToSessionType",
            "ProgramArguments",
            "RunAtLoad",
        ]
    );
    assert_eq!(
        dict.get("Label").and_then(Plist::as_string),
        Some(TRAY_LABEL)
    );
    assert_eq!(
        string_array(dict.get("ProgramArguments")),
        [
            "/usr/bin/open".to_string(),
            "-n".to_string(),
            "-g".to_string(),
            app.to_string(),
        ]
    );
    assert_eq!(
        dict.get("RunAtLoad").and_then(Plist::as_boolean),
        Some(true)
    );
    assert_eq!(
        dict.get("LimitLoadToSessionType")
            .and_then(Plist::as_string),
        Some("Aqua")
    );
    assert_eq!(
        string_array(dict.get("AssociatedBundleIdentifiers")),
        [TRAY_LABEL.to_string()]
    );
}

fn whatsapp_entry(document: &Value) -> &Value {
    document
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.get("whatsapp"))
        .expect("mcpServers.whatsapp")
}

fn assert_other_keys_kept(original: &Value, updated: &Value) {
    let original_root = original
        .as_object()
        .expect("original desktop config is an object");
    let updated_root = updated
        .as_object()
        .expect("updated desktop config is an object");
    for (key, value) in original_root {
        if key == "mcpServers" {
            let original_servers = value.as_object().expect("original mcpServers");
            let updated_servers = updated_root
                .get("mcpServers")
                .and_then(Value::as_object)
                .expect("mcpServers after install");
            for (name, server) in original_servers {
                if name == "whatsapp" {
                    continue;
                }
                assert_eq!(
                    updated_servers.get(name),
                    Some(server),
                    "server {name} was not kept"
                );
            }
            let mut extra: Vec<&str> = updated_servers
                .keys()
                .map(String::as_str)
                .filter(|name| *name != "whatsapp" && !original_servers.contains_key(*name))
                .collect();
            extra.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
            assert!(extra.is_empty(), "unexpected servers {extra:?}");
        } else {
            assert_eq!(
                updated_root.get(key),
                Some(value),
                "top-level key {key} was not kept"
            );
        }
    }
    let mut extra_top: Vec<&str> = updated_root
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "mcpServers" && !original_root.contains_key(*key))
        .collect();
    extra_top.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert!(
        extra_top.is_empty(),
        "unexpected top-level keys {extra_top:?}"
    );
}

fn assert_success(ran: &Ran) {
    assert_eq!(ran.code, 0, "stdout {}\nstderr {}", ran.stdout, ran.stderr);
}

#[test]
fn second_install_keeps_config_plists_and_desktop_registration() {
    let home = TempDir::new().expect("temp home");
    let (_app_root, exe, app) = place_app();
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).expect("bin dir");

    let config_bytes = b"# keep-on-upgrade\nanswer = 7\n";
    let config = config_path(home.path());
    write_bytes(&config, config_bytes);

    let seeded = original_desktop();
    let desktop = desktop_path(home.path());
    write_bytes(&desktop, &seeded);
    let original: Value = serde_json::from_slice(&seeded).expect("original json");
    let claude_dir = desktop.parent().expect("claude dir").to_path_buf();
    let installed_exe = exe.to_str().expect("exe utf-8");
    let installed_app = app.to_str().expect("app utf-8");
    let expected_whatsapp = serde_json::json!({
        "command": installed_exe,
        "args": ["serve"],
    });

    let first = run_install(&exe, home.path(), &bin);
    assert_success(&first);
    assert_eq!(fs::read(&config).expect("config after first"), config_bytes);
    let sync_after_first = fs::read(sync_plist(home.path())).expect("sync plist");
    let tray_after_first = fs::read(tray_plist(home.path())).expect("tray plist");
    assert_sync_plist(&sync_plist(home.path()), installed_app);
    assert_tray_plist(&tray_plist(home.path()), installed_app);
    let desktop_after_first = fs::read(&desktop).expect("desktop after first");
    let after_first: Value = serde_json::from_slice(&desktop_after_first).expect("json");
    assert_eq!(whatsapp_entry(&after_first), &expected_whatsapp);
    assert_other_keys_kept(&original, &after_first);
    let first_backups = backup_names(&claude_dir);
    assert_eq!(first_backups.len(), 1, "{first_backups:?}");
    assert_eq!(
        fs::read(claude_dir.join(&first_backups[0])).expect("first backup"),
        seeded
    );

    let second = run_install(&exe, home.path(), &bin);
    assert_success(&second);
    assert_eq!(
        fs::read(&config).expect("config after second"),
        config_bytes
    );
    assert_eq!(
        fs::read(sync_plist(home.path())).expect("sync plist after second"),
        sync_after_first
    );
    assert_eq!(
        fs::read(tray_plist(home.path())).expect("tray plist after second"),
        tray_after_first
    );
    let after_second: Value =
        serde_json::from_slice(&fs::read(&desktop).expect("desktop after second"))
            .expect("json after second");
    assert_eq!(
        whatsapp_entry(&after_first),
        whatsapp_entry(&after_second),
        "mcpServers.whatsapp changed on the second install"
    );
    assert_eq!(whatsapp_entry(&after_second), &expected_whatsapp);
    assert_other_keys_kept(&original, &after_second);

    let second_backups = backup_names(&claude_dir);
    assert_eq!(second_backups.len(), 2, "{second_backups:?}");
    let added: Vec<&String> = second_backups
        .iter()
        .filter(|name| !first_backups.iter().any(|kept| kept == *name))
        .collect();
    assert_eq!(added.len(), 1, "{second_backups:?}");
    assert_eq!(
        fs::read(claude_dir.join(added[0])).expect("second backup"),
        desktop_after_first
    );
    assert_eq!(
        fs::read(claude_dir.join(&first_backups[0])).expect("first backup kept"),
        seeded
    );
}
