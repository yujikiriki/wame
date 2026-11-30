//! Dry runs of the installer scripts.
//!
//! Each run sets `HOME` to a temp directory and `WAME_TEST=1`. Script runs also
//! set `WAME_PKG_DRY_RUN=1` and `WAME_PKG_ROOT` to a temp directory. They never
//! call the real `launchctl`, `pkill`, `sudo`, `claude`, or `installer`.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

const ALICE: &str = "alice";
const ALICE_UID: &str = "4242";
const ALICE_HOME: &str = "/Users/alice";

const SCRIPTS: [&str; 3] = [
    "packaging/scripts/preinstall",
    "packaging/scripts/postinstall",
    "packaging/uninstall.sh",
];

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Layout {
    home: TempDir,
    root: TempDir,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|err| panic!("repo root: {err}"))
}

fn script_path(rel: &str) -> PathBuf {
    repo_root().join(rel)
}

fn layout() -> Layout {
    Layout {
        home: TempDir::new().expect("temp HOME"),
        root: TempDir::new().expect("temp WAME_PKG_ROOT"),
    }
}

fn app_binary(root: &Path) -> PathBuf {
    root.join("Applications/Wame.app/Contents/MacOS/wame")
}

fn bin_link(root: &Path) -> PathBuf {
    root.join("usr/local/bin/wame")
}

fn default_path(home: &str) -> String {
    format!("{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin")
}

fn mkdir_line(root: &Path) -> String {
    format!("+ mkdir -p {}/usr/local/bin", root.display())
}

fn link_line(root: &Path) -> String {
    format!(
        "+ ln -sfn {} {}",
        app_binary(root).display(),
        bin_link(root).display()
    )
}

fn dscl_line(user: &str) -> String {
    format!("+ dscl . -read /Users/{user} UserShell")
}

fn install_line(root: &Path, path: &str) -> String {
    format!(
        "+ launchctl asuser {ALICE_UID} sudo -u {ALICE} -H env HOME={ALICE_HOME} PATH={path} {} install --yes --launch-agent --login-item",
        app_binary(root).display()
    )
}

fn uninstall_line(root: &Path, path: &str, purge: bool) -> String {
    let purge_arg = if purge { " --purge" } else { "" };
    format!(
        "+ launchctl asuser {ALICE_UID} sudo -u {ALICE} -H env HOME={ALICE_HOME} PATH={path} {} uninstall --yes{purge_arg}",
        app_binary(root).display()
    )
}

fn rm_link_line(root: &Path) -> String {
    format!("+ rm {}", bin_link(root).display())
}

fn rm_app_line(root: &Path) -> String {
    format!("+ rm -rf {}/Applications/Wame.app", root.display())
}

fn pkgutil_line() -> &'static str {
    "+ pkgutil --forget dev.wame.pkg"
}

fn joined(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn run_script(
    rel: &str,
    layout: &Layout,
    user: &str,
    extra: &[(&str, &str)],
    args: &[&str],
) -> Ran {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(script_path(rel));
    cmd.args(args);
    cmd.env("HOME", layout.home.path());
    cmd.env("WAME_TEST", "1");
    cmd.env("WAME_PKG_DRY_RUN", "1");
    cmd.env("WAME_PKG_ROOT", layout.root.path());
    cmd.env("WAME_PKG_CONSOLE_USER", user);
    cmd.env_remove("WAME_PKG_UID");
    cmd.env_remove("WAME_PKG_HOME");
    cmd.env_remove("WAME_PKG_ASSUME_ROOT");
    cmd.env_remove("WAME_PKG_USER_SHELL");
    for (key, value) in extra {
        cmd.env(key, value);
    }
    let output = cmd
        .output()
        .unwrap_or_else(|err| panic!("run {rel}: {err}"));
    Ran {
        code: output.status.code().unwrap_or(127),
        stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
    }
}

fn alice_env() -> [(&'static str, &'static str); 2] {
    [("WAME_PKG_UID", ALICE_UID), ("WAME_PKG_HOME", ALICE_HOME)]
}

fn succeed(ran: &Ran) {
    assert_eq!(
        ran.code, 0,
        "exit {}\nstdout:\n{}\nstderr:\n{}",
        ran.code, ran.stdout, ran.stderr
    );
    assert_eq!(ran.stderr, "", "stderr:\n{}", ran.stderr);
}

fn write_executable(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent dir");
    }
    fs::write(path, body).expect("write script");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod script");
}

fn place_link(root: &Path, target: &Path) {
    let link = bin_link(root);
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).expect("bin dir");
    }
    symlink(target, &link).expect("symlink");
}

fn shell_printing_claude(prelude: &str, status: i32) -> String {
    let mut body = String::from("#!/bin/sh\n");
    body.push_str("dir=\"$HOME/claude-bin\"\n");
    body.push_str("mkdir -p \"$dir\"\n");
    body.push_str("printf '%s\\n' '#!/bin/sh' > \"$dir/claude\"\n");
    body.push_str("chmod 755 \"$dir/claude\"\n");
    body.push_str(prelude);
    body.push_str("printf '%s\\n' \"$dir/claude\"\n");
    body.push_str(&format!("exit {status}\n"));
    body
}

fn created_claude_dir(layout: &Layout) -> PathBuf {
    layout.home.path().join("claude-bin")
}

fn path_with_created_claude(layout: &Layout) -> String {
    format!(
        "{}:{}",
        created_claude_dir(layout).display(),
        default_path(ALICE_HOME)
    )
}

/// Runs postinstall or uninstall.sh with a fake login shell. `prepend_created`
/// expects PATH to start with the directory of the executable that shell created.
fn assert_login_shell_path(
    install: bool,
    name: &str,
    body: &str,
    prepend_created: bool,
    created_file_exists: bool,
) -> Ran {
    let layout = layout();
    let root = layout.root.path();
    let shell = layout.home.path().join(name);
    write_executable(&shell, body);
    let shell_text = shell.to_str().expect("utf-8 shell path").to_string();
    let path = if prepend_created {
        path_with_created_claude(&layout)
    } else {
        default_path(ALICE_HOME)
    };
    let sudo = format!("+ sudo -u {ALICE} -H {shell_text} -lc command -v claude");
    let (rel, env_root) = if install {
        ("packaging/scripts/postinstall", false)
    } else {
        ("packaging/uninstall.sh", true)
    };
    let ran = if env_root {
        let env = [
            ("WAME_PKG_UID", ALICE_UID),
            ("WAME_PKG_HOME", ALICE_HOME),
            ("WAME_PKG_USER_SHELL", shell_text.as_str()),
            ("WAME_PKG_ASSUME_ROOT", "1"),
        ];
        run_script(rel, &layout, ALICE, &env, &[])
    } else {
        let env = [
            ("WAME_PKG_UID", ALICE_UID),
            ("WAME_PKG_HOME", ALICE_HOME),
            ("WAME_PKG_USER_SHELL", shell_text.as_str()),
        ];
        run_script(rel, &layout, ALICE, &env, &[])
    };
    succeed(&ran);
    let mut lines = Vec::new();
    if install {
        lines.push(mkdir_line(root));
        lines.push(link_line(root));
    }
    lines.push(sudo);
    if install {
        lines.push(install_line(root, &path));
    } else {
        lines.push(uninstall_line(root, &path, false));
        lines.push(rm_app_line(root));
        lines.push(pkgutil_line().to_string());
    }
    assert_eq!(ran.stdout, joined(&lines));
    let created = created_claude_dir(&layout).join("claude");
    assert_eq!(
        created.is_file(),
        created_file_exists,
        "created executable at {} exists={}",
        created.display(),
        created.is_file()
    );
    if body.contains("Welcome to fish") {
        assert!(
            !ran.stdout.contains("Welcome to fish"),
            "greeting leaked into PATH or the log\n{}",
            ran.stdout
        );
    }
    ran
}

#[test]
fn scripts_are_executable() {
    for rel in SCRIPTS {
        let path = script_path(rel);
        let mode = fs::metadata(&path)
            .unwrap_or_else(|err| panic!("{rel}: {err}"))
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "{rel} mode {mode:o} is not executable");
    }
}

#[test]
fn scripts_pass_sh_n() {
    let layout = layout();
    for rel in SCRIPTS {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-n");
        cmd.arg(script_path(rel));
        cmd.env("HOME", layout.home.path());
        cmd.env("WAME_TEST", "1");
        let output = cmd
            .output()
            .unwrap_or_else(|err| panic!("sh -n {rel}: {err}"));
        let stderr = String::from_utf8(output.stderr).expect("utf-8 stderr");
        assert!(output.status.success(), "sh -n {rel} failed\n{stderr}");
    }
}

#[test]
fn preinstall_real_user_stops_the_tray() {
    let layout = layout();
    let ran = run_script(
        "packaging/scripts/preinstall",
        &layout,
        ALICE,
        &alice_env(),
        &[],
    );
    succeed(&ran);
    let expected = joined(&[
        format!("+ launchctl bootout gui/{ALICE_UID}/dev.wame.tray"),
        format!("+ pkill -x wame-tray -U {ALICE_UID}"),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn preinstall_root_logs_no_console_user() {
    let layout = layout();
    let ran = run_script("packaging/scripts/preinstall", &layout, "root", &[], &[]);
    succeed(&ran);
    assert_eq!(ran.stdout, "no console user\n");
}

#[test]
fn preinstall_empty_user_logs_no_console_user() {
    let layout = layout();
    let ran = run_script("packaging/scripts/preinstall", &layout, "", &[], &[]);
    succeed(&ran);
    assert_eq!(ran.stdout, "no console user\n");
}

#[test]
fn preinstall_loginwindow_logs_no_console_user() {
    let layout = layout();
    let ran = run_script(
        "packaging/scripts/preinstall",
        &layout,
        "loginwindow",
        &[],
        &[],
    );
    succeed(&ran);
    assert_eq!(ran.stdout, "no console user\n");
}

#[test]
fn postinstall_real_user_links_wame_and_runs_install() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script(
        "packaging/scripts/postinstall",
        &layout,
        ALICE,
        &alice_env(),
        &[],
    );
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        dscl_line(ALICE),
        install_line(root, &path),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_root_skips_per_person_setup() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script("packaging/scripts/postinstall", &layout, "root", &[], &[]);
    succeed(&ran);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        "no console user; per-person setup skipped".to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_empty_user_skips_per_person_setup() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script("packaging/scripts/postinstall", &layout, "", &[], &[]);
    succeed(&ran);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        "no console user; per-person setup skipped".to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_loginwindow_skips_per_person_setup() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script(
        "packaging/scripts/postinstall",
        &layout,
        "loginwindow",
        &[],
        &[],
    );
    succeed(&ran);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        "no console user; per-person setup skipped".to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_login_shell_prepends_claude_directory() {
    let ran = assert_login_shell_path(
        true,
        "fake-shell",
        &shell_printing_claude("", 0),
        true,
        true,
    );
    assert!(
        !ran.stdout.contains(&dscl_line(ALICE)),
        "dscl ran even though WAME_PKG_USER_SHELL was set\n{}",
        ran.stdout
    );
}

#[test]
fn postinstall_silent_login_shell_uses_default_path() {
    let layout = layout();
    let root = layout.root.path();
    let shell = layout.home.path().join("silent-shell");
    write_executable(&shell, "#!/bin/sh\nexit 0\n");
    let shell_text = shell.to_str().expect("utf-8 shell path").to_string();
    let env = [
        ("WAME_PKG_UID", ALICE_UID),
        ("WAME_PKG_HOME", ALICE_HOME),
        ("WAME_PKG_USER_SHELL", shell_text.as_str()),
    ];
    let ran = run_script("packaging/scripts/postinstall", &layout, ALICE, &env, &[]);
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        format!("+ sudo -u {ALICE} -H {shell_text} -lc command -v claude"),
        install_line(root, &path),
    ]);
    assert_eq!(ran.stdout, expected);
    assert!(
        !path.starts_with("/opt/fake/bin"),
        "default PATH must not start with the claude directory"
    );
}

#[test]
fn postinstall_logs_replaced_non_matching_target() {
    let layout = layout();
    let root = layout.root.path();
    place_link(root, Path::new("/opt/homebrew/bin/wame"));
    let ran = run_script(
        "packaging/scripts/postinstall",
        &layout,
        ALICE,
        &alice_env(),
        &[],
    );
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        mkdir_line(root),
        "replaced non-matching target: /opt/homebrew/bin/wame".to_string(),
        link_line(root),
        dscl_line(ALICE),
        install_line(root, &path),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_matching_link_is_not_logged_as_replaced() {
    let layout = layout();
    let root = layout.root.path();
    place_link(root, &app_binary(root));
    let ran = run_script(
        "packaging/scripts/postinstall",
        &layout,
        ALICE,
        &alice_env(),
        &[],
    );
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        dscl_line(ALICE),
        install_line(root, &path),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn uninstall_refuses_without_root() {
    let layout = layout();
    let root = layout.root.path();
    place_link(root, &app_binary(root));
    let ran = run_script("packaging/uninstall.sh", &layout, ALICE, &alice_env(), &[]);
    assert_eq!(
        ran.code, 1,
        "stdout:\n{}\nstderr:\n{}",
        ran.stdout, ran.stderr
    );
    assert_eq!(ran.stdout, "");
    assert_eq!(ran.stderr, "uninstall.sh: must be run as root\n");
    assert!(
        bin_link(root).symlink_metadata().is_ok(),
        "refusing uninstall removed the link"
    );
}

#[test]
fn uninstall_removes_link_only_when_it_points_into_the_app() {
    let into = layout();
    place_link(into.root.path(), &app_binary(into.root.path()));
    let env = [
        ("WAME_PKG_UID", ALICE_UID),
        ("WAME_PKG_HOME", ALICE_HOME),
        ("WAME_PKG_ASSUME_ROOT", "1"),
    ];
    let into_ran = run_script("packaging/uninstall.sh", &into, ALICE, &env, &[]);
    succeed(&into_ran);
    let path = default_path(ALICE_HOME);
    let into_root = into.root.path();
    let expected = joined(&[
        dscl_line(ALICE),
        uninstall_line(into_root, &path, false),
        rm_link_line(into_root),
        rm_app_line(into_root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(into_ran.stdout, expected);
    assert!(
        bin_link(into_root).symlink_metadata().is_ok(),
        "dry run removed the in-app link"
    );

    let outside = layout();
    place_link(outside.root.path(), Path::new("/opt/homebrew/bin/wame"));
    let outside_ran = run_script("packaging/uninstall.sh", &outside, ALICE, &env, &[]);
    succeed(&outside_ran);
    let outside_root = outside.root.path();
    let expected_outside = joined(&[
        dscl_line(ALICE),
        uninstall_line(outside_root, &path, false),
        rm_app_line(outside_root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(outside_ran.stdout, expected_outside);
    assert!(
        bin_link(outside_root).symlink_metadata().is_ok(),
        "dry run removed the outside link"
    );
}

#[test]
fn uninstall_passes_purge() {
    let layout = layout();
    let root = layout.root.path();
    let env = [
        ("WAME_PKG_UID", ALICE_UID),
        ("WAME_PKG_HOME", ALICE_HOME),
        ("WAME_PKG_ASSUME_ROOT", "1"),
    ];
    let ran = run_script("packaging/uninstall.sh", &layout, ALICE, &env, &["--purge"]);
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        dscl_line(ALICE),
        uninstall_line(root, &path, true),
        rm_app_line(root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
    assert!(
        !ran.stdout.contains("uninstall --yes\n") && ran.stdout.contains("uninstall --yes --purge"),
        "purge was not passed through\n{}",
        ran.stdout
    );
}

#[test]
fn uninstall_root_skips_per_person_step() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        "root",
        &[("WAME_PKG_ASSUME_ROOT", "1")],
        &[],
    );
    succeed(&ran);
    let expected = joined(&[rm_app_line(root), pkgutil_line().to_string()]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn uninstall_empty_user_skips_per_person_step() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        "",
        &[("WAME_PKG_ASSUME_ROOT", "1")],
        &[],
    );
    succeed(&ran);
    let expected = joined(&[rm_app_line(root), pkgutil_line().to_string()]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn uninstall_loginwindow_skips_per_person_step() {
    let layout = layout();
    let root = layout.root.path();
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        "loginwindow",
        &[("WAME_PKG_ASSUME_ROOT", "1")],
        &[],
    );
    succeed(&ran);
    let expected = joined(&[rm_app_line(root), pkgutil_line().to_string()]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn postinstall_noisy_login_shell_prepends_only_the_claude_directory() {
    assert_login_shell_path(
        true,
        "noisy-shell",
        &shell_printing_claude("printf '%s\\n' 'Welcome to fish'\n", 0),
        true,
        true,
    );
}

#[test]
fn postinstall_alias_style_claude_output_uses_default_path() {
    assert_login_shell_path(
        true,
        "alias-shell",
        "#!/bin/sh\nprintf '%s\\n' 'claude: aliased to /x/y'\nexit 0\n",
        false,
        false,
    );
}

#[test]
fn postinstall_failing_login_shell_uses_default_path() {
    assert_login_shell_path(
        true,
        "failing-shell",
        &shell_printing_claude("", 3),
        false,
        true,
    );
}

#[test]
fn postinstall_missing_claude_path_uses_default_path() {
    assert_login_shell_path(
        true,
        "missing-shell",
        "#!/bin/sh\nprintf '%s\\n' \"$HOME/missing/claude\"\nexit 0\n",
        false,
        false,
    );
}

#[test]
fn uninstall_noisy_login_shell_prepends_only_the_claude_directory() {
    assert_login_shell_path(
        false,
        "noisy-shell",
        &shell_printing_claude("printf '%s\\n' 'Welcome to fish'\n", 0),
        true,
        true,
    );
}

#[test]
fn uninstall_alias_style_claude_output_uses_default_path() {
    assert_login_shell_path(
        false,
        "alias-shell",
        "#!/bin/sh\nprintf '%s\\n' 'claude: aliased to /x/y'\nexit 0\n",
        false,
        false,
    );
}

#[test]
fn uninstall_failing_login_shell_uses_default_path() {
    assert_login_shell_path(
        false,
        "failing-shell",
        &shell_printing_claude("", 3),
        false,
        true,
    );
}

#[test]
fn uninstall_missing_claude_path_uses_default_path() {
    assert_login_shell_path(
        false,
        "missing-shell",
        "#!/bin/sh\nprintf '%s\\n' \"$HOME/missing/claude\"\nexit 0\n",
        false,
        false,
    );
}

#[test]
fn missing_uid_skips_per_person_setup_and_still_links() {
    let layout = layout();
    let root = layout.root.path();
    let pre = run_script(
        "packaging/scripts/preinstall",
        &layout,
        "nosuchuser_zz",
        &[],
        &[],
    );
    succeed(&pre);
    assert_eq!(pre.stdout, "cannot resolve uid; per-person setup skipped\n");

    let post = run_script(
        "packaging/scripts/postinstall",
        &layout,
        "nosuchuser_zz",
        &[],
        &[],
    );
    succeed(&post);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        "cannot resolve uid; per-person setup skipped".to_string(),
    ]);
    assert_eq!(post.stdout, expected);
}

#[test]
fn uninstall_missing_uid_still_removes_app_link_and_receipt() {
    let layout = layout();
    let root = layout.root.path();
    place_link(root, &app_binary(root));
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        "nosuchuser_zz",
        &[("WAME_PKG_ASSUME_ROOT", "1")],
        &[],
    );
    succeed(&ran);
    let expected = joined(&[
        "cannot resolve uid; per-person setup skipped".to_string(),
        rm_link_line(root),
        rm_app_line(root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
}

#[test]
fn empty_home_skips_per_person_setup() {
    let layout = layout();
    let root = layout.root.path();
    let post = run_script(
        "packaging/scripts/postinstall",
        &layout,
        ALICE,
        &[("WAME_PKG_UID", ALICE_UID), ("WAME_PKG_HOME", "")],
        &[],
    );
    succeed(&post);
    let expected = joined(&[
        mkdir_line(root),
        link_line(root),
        "cannot resolve home; per-person setup skipped".to_string(),
    ]);
    assert_eq!(post.stdout, expected);
    assert!(
        !post.stdout.contains("HOME=") && !post.stdout.contains("PATH=/.local/bin"),
        "empty home was passed to launchctl\n{}",
        post.stdout
    );

    let un = run_script(
        "packaging/uninstall.sh",
        &layout,
        ALICE,
        &[
            ("WAME_PKG_UID", ALICE_UID),
            ("WAME_PKG_HOME", ""),
            ("WAME_PKG_ASSUME_ROOT", "1"),
        ],
        &[],
    );
    succeed(&un);
    let expected_un = joined(&[
        "cannot resolve home; per-person setup skipped".to_string(),
        rm_app_line(root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(un.stdout, expected_un);
    assert!(!un.stdout.contains("HOME="), "{}", un.stdout);
}

#[test]
fn assume_root_is_ignored_unless_dry_run() {
    let layout = layout();
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        ALICE,
        &[("WAME_PKG_DRY_RUN", "0"), ("WAME_PKG_ASSUME_ROOT", "1")],
        &[],
    );
    assert_eq!(
        ran.code, 1,
        "stdout:\n{}\nstderr:\n{}",
        ran.stdout, ran.stderr
    );
    assert_eq!(ran.stdout, "");
    assert_eq!(ran.stderr, "uninstall.sh: must be run as root\n");
}

#[test]
fn uninstall_keeps_a_regular_file_at_the_link_path() {
    let layout = layout();
    let root = layout.root.path();
    let link = bin_link(root);
    fs::create_dir_all(link.parent().expect("bin parent")).expect("bin dir");
    fs::write(&link, "not a symlink\n").expect("regular file");
    let ran = run_script(
        "packaging/uninstall.sh",
        &layout,
        ALICE,
        &[
            ("WAME_PKG_UID", ALICE_UID),
            ("WAME_PKG_HOME", ALICE_HOME),
            ("WAME_PKG_ASSUME_ROOT", "1"),
        ],
        &[],
    );
    succeed(&ran);
    let path = default_path(ALICE_HOME);
    let expected = joined(&[
        dscl_line(ALICE),
        uninstall_line(root, &path, false),
        rm_app_line(root),
        pkgutil_line().to_string(),
    ]);
    assert_eq!(ran.stdout, expected);
    assert_eq!(
        fs::read_to_string(&link).expect("regular file kept"),
        "not a symlink\n"
    );
}
