//! Packaging description files: the app `Info.plist` template, the component
//! property list, the product distribution, and the installer pages.
//!
//! The privacy-notice oracle is whatever `wame install` prints when the answer
//! is `n` under a temporary `HOME`. Property-list oracles are the keys named
//! for `Wame.app` and the installer distribution. Nothing here reads a real
//! home directory, LaunchAgents folder, or `/Applications`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Substituted into `@VERSION@`. Distinct from the workspace version so a
/// hardcoded `0.1.0` cannot satisfy the version keys.
const SENTINEL_VERSION: &str = "9.9.9-packaging-test";

const PROMPT: &str = "Continue? [y/N]";

/// What the installer will set up, from the package contract.
const WELCOME_SETUP: &[&str] = &[
    "Wame.app",
    "PATH",
    "Claude Desktop",
    "Claude Code",
    "background sync",
    "login item",
];

/// Phrases the conclusion page must contain, from FR-009 and the package contract.
const CONCLUSION_PHRASES: &[&str] = &[
    "System Settings",
    "Full Disk Access",
    "Wame",
    "restart Claude Desktop",
    "Run doctor",
    "claude mcp list",
    "whatsapp",
    "wame install --claude-code --yes",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn packaging_file(relative: &str) -> PathBuf {
    repo_root().join("packaging").join(relative)
}

fn read_packaging(relative: &str) -> String {
    let path = packaging_file(relative);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn plutil_present() -> bool {
    match Command::new("plutil").arg("-help").output() {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("plutil is missing; skipping property-list checks");
            false
        }
        Err(err) => panic!("could not run plutil: {err}"),
    }
}

fn write_substituted(dir: &Path, source_relative: &str, dest_name: &str) -> (String, PathBuf) {
    let original = read_packaging(source_relative);
    let substituted = original.replace("@VERSION@", SENTINEL_VERSION);
    let dest = dir.join(dest_name);
    fs::write(&dest, &substituted).unwrap_or_else(|err| panic!("write {}: {err}", dest.display()));
    (original, dest)
}

fn plutil_lint(path: &Path) {
    let output = Command::new("plutil")
        .arg("-lint")
        .arg(path)
        .output()
        .expect("plutil -lint");
    assert!(
        output.status.success(),
        "plutil -lint {} failed: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn plist_xml_value(path: &Path, keypath: &str) -> String {
    let output = Command::new("plutil")
        .args(["-extract", keypath, "xml1", "-o", "-"])
        .arg(path)
        .output()
        .expect("plutil -extract");
    assert!(
        output.status.success(),
        "plutil -extract {keypath} {} failed: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("plutil xml is utf-8")
}

fn assert_plist_string(path: &Path, keypath: &str, expected: &str) {
    let xml = plist_xml_value(path, keypath);
    let needle = format!("<string>{expected}</string>");
    assert!(
        xml.contains(&needle),
        "{keypath} in {} is {xml}, expected {needle}",
        path.display()
    );
}

fn assert_plist_bool(path: &Path, keypath: &str, expected: bool) {
    let xml = plist_xml_value(path, keypath);
    let needle = if expected { "<true/>" } else { "<false/>" };
    let spaced = if expected { "<true />" } else { "<false />" };
    assert!(
        xml.contains(needle) || xml.contains(spaced),
        "{keypath} in {} is {xml}, expected boolean {expected}",
        path.display()
    );
}

fn assert_contains_in_order(text: &str, phrases: &[&str]) {
    let mut from = 0usize;
    for phrase in phrases {
        let found = text[from..]
            .find(phrase)
            .unwrap_or_else(|| panic!("{phrase:?} missing after byte {from} in {text}"));
        from += found + phrase.len();
    }
}

/// Text printed before `Continue? [y/N]` when install is declined.
fn notice_printed_when_declined() -> String {
    let home = TempDir::new().expect("temp home");
    let bin = home.path().join("bin");
    fs::create_dir(&bin).expect("empty PATH dir");

    let mut cmd = assert_cmd::Command::cargo_bin("wame").expect("wame binary");
    cmd.arg("install");
    cmd.env("HOME", home.path());
    cmd.env("WAME_TEST", "1");
    cmd.env("PATH", &bin);
    cmd.current_dir(home.path());
    cmd.write_stdin("n\n");
    let asserted = cmd.assert();
    let output = asserted.get_output();
    let stdout = String::from_utf8(output.stdout.clone()).expect("utf-8 stdout");
    let stderr = String::from_utf8(output.stderr.clone()).expect("utf-8 stderr");
    assert_eq!(
        output.status.code(),
        Some(1),
        "declined install should exit 1\nstdout {stdout}\nstderr {stderr}"
    );
    assert!(
        stdout.contains(PROMPT),
        "stdout did not ask to continue: {stdout}"
    );
    let notice = stdout
        .lines()
        .take_while(|line| *line != PROMPT)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !notice.trim().is_empty(),
        "declined install printed no notice before the prompt: {stdout}"
    );
    assert!(
        !home.path().join("Library").exists(),
        "declined install wrote under the temp HOME"
    );
    notice
}

#[test]
fn info_plist_template_lints_and_has_the_wame_app_keys() {
    if !plutil_present() {
        return;
    }
    let dir = TempDir::new().expect("temp dir");
    let (original, plist) = write_substituted(dir.path(), "Info.plist.in", "Info.plist");
    assert!(
        original.contains("@VERSION@"),
        "Info.plist.in must keep the @VERSION@ placeholder"
    );
    assert!(
        !original.contains(SENTINEL_VERSION),
        "Info.plist.in must not hardcode the test version"
    );
    assert_ne!(
        original,
        fs::read_to_string(&plist).expect("read substituted plist"),
        "@VERSION@ was not substituted"
    );

    plutil_lint(&plist);
    assert_plist_string(&plist, "CFBundleIdentifier", "dev.wame.tray");
    assert_plist_string(&plist, "CFBundleName", "Wame");
    assert_plist_string(&plist, "CFBundleDisplayName", "Wame");
    assert_plist_string(&plist, "CFBundleExecutable", "wame-tray");
    assert_plist_string(&plist, "CFBundlePackageType", "APPL");
    assert_plist_string(&plist, "CFBundleShortVersionString", SENTINEL_VERSION);
    assert_plist_string(&plist, "CFBundleVersion", SENTINEL_VERSION);
    assert_plist_bool(&plist, "LSUIElement", true);
    assert_plist_string(&plist, "LSMinimumSystemVersion", "13.0");
    let copyright = plist_xml_value(&plist, "NSHumanReadableCopyright");
    assert!(
        copyright.contains("<string>") && !copyright.contains("<string></string>"),
        "NSHumanReadableCopyright must be a non-empty string, got {copyright}"
    );
    assert!(
        copyright.contains("Copyright"),
        "NSHumanReadableCopyright must be a copyright string, got {copyright}"
    );
}

#[test]
fn component_plist_is_not_relocatable() {
    if !plutil_present() {
        return;
    }
    let dir = TempDir::new().expect("temp dir");
    let (_original, plist) = write_substituted(dir.path(), "component.plist", "component.plist");
    plutil_lint(&plist);
    assert_plist_bool(&plist, "0.BundleIsRelocatable", false);
    assert_plist_string(&plist, "0.RootRelativeBundlePath", "Applications/Wame.app");
    let missing = Command::new("plutil")
        .args(["-extract", "1.RootRelativeBundlePath", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .expect("plutil -extract second component");
    assert!(
        !missing.status.success(),
        "component.plist must describe only Applications/Wame.app"
    );
}

#[test]
fn distribution_pins_host_architecture_and_macos_13() {
    let text = read_packaging("distribution.xml");
    assert!(
        text.contains("<installer-gui-script"),
        "distribution.xml must be a productbuild distribution"
    );
    assert!(
        text.contains("<title>Wame</title>"),
        "distribution title must be Wame"
    );
    assert!(
        text.contains("file=\"welcome.html\""),
        "distribution must use welcome.html"
    );
    assert!(
        text.contains("file=\"conclusion.html\""),
        "distribution must use conclusion.html"
    );
    assert!(
        text.contains("customize=\"never\""),
        "distribution must set customize=\"never\""
    );
    assert!(
        text.contains("hostArchitectures=\"x86_64,arm64\""),
        "distribution must set hostArchitectures=\"x86_64,arm64\""
    );
    assert!(
        text.contains("min=\"13.0\""),
        "distribution must require macOS 13.0"
    );
    assert!(
        text.contains("enable_localSystem=\"true\""),
        "distribution must enable the local system domain"
    );
    assert!(
        text.contains("enable_anywhere=\"false\""),
        "distribution must not enable the anywhere domain"
    );
    assert!(
        text.contains("enable_currentUserHome=\"false\""),
        "distribution must not enable the current-user home domain"
    );
    assert!(
        text.contains("id=\"dev.wame.pkg\""),
        "distribution must reference package id dev.wame.pkg"
    );
}

#[test]
fn welcome_page_contains_the_declined_install_notice() {
    let notice = notice_printed_when_declined();
    let welcome = read_packaging("resources/welcome.html");
    assert!(
        welcome.contains(&notice),
        "welcome page does not contain the notice {notice:?}"
    );
    assert_contains_in_order(&welcome, WELCOME_SETUP);
}

#[test]
fn conclusion_page_states_the_follow_up_steps() {
    let conclusion = read_packaging("resources/conclusion.html");
    assert_contains_in_order(&conclusion, CONCLUSION_PHRASES);
}
