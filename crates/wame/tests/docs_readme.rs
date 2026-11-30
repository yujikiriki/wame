//! Oracles for `README.md` (FR-030).
//!
//! Headings, the fixed download URL, uninstall commands, and the one-time
//! signing steps are written here from the installer contracts and quickstart
//! §5. The README is only read. Nothing here asks the file what the expected
//! value should be.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use tempfile::TempDir;

/// Fixed latest installer. Contract: release-pipeline.md "Fixed download link".
const LATEST: &str = "https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg";

/// Level-2 headings FR-030 adds. Each must occur once, as its own heading.
const REQUIRED_H2: [&str; 3] = ["Install with the .pkg", "Uninstall", "Releases"];

/// Terminal-launch advice the menu-bar section must no longer give.
const GONE: &str = "Keep the launching shell open";

/// Install-with-the-.pkg section, in the order a person meets them:
/// download, Open Anyway, Full Disk Access for Wame, Run doctor, then what
/// the package sets up (package.md welcome and conclusion; site.md install).
const INSTALL_IN_ORDER: [&str; 11] = [
    LATEST,
    "Open Anyway",
    "Full Disk Access",
    "Wame",
    "Run doctor",
    "/Applications/Wame.app",
    "/usr/local/bin/wame",
    "Claude Desktop",
    "Claude Code",
    "background sync",
    "login item",
];

/// Uninstall section: per-person command, then the root script, then purge.
const UNINSTALL_IN_ORDER: [&str; 3] = [
    "wame uninstall",
    "sudo /Applications/Wame.app/Contents/Resources/uninstall.sh",
    "--purge",
];

/// Releases section: tag and artifacts, secrets, then quickstart §5 plus the
/// requirement that the certificate is trusted for code signing.
const RELEASES_IN_ORDER: [&str; 12] = [
    "v<version>",
    "Wame.pkg",
    "SHA256SUMS",
    "MACOS_CERT_P12",
    "wame Local Signing",
    "MACOS_CERT_PASSWORD",
    "Certificate Assistant",
    "Code Signing",
    "Always Trust",
    "security find-identity -v -p codesigning",
    "ad hoc",
    "runner",
];

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestEnv {
    _guard: MutexGuard<'static, ()>,
    previous_home: Option<OsString>,
    previous_test: Option<OsString>,
    _home: TempDir,
}

fn isolate_process_env() -> TestEnv {
    let home = TempDir::new().expect("temp home");
    let guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let previous_home = std::env::var_os("HOME");
    let previous_test = std::env::var_os("WAME_TEST");
    // SAFETY: ENV_LOCK is held until TestEnv drops, and drop restores both
    // variables before that guard is released. Tests in this binary are the
    // only code that takes the lock.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("WAME_TEST", "1");
    }
    TestEnv {
        _guard: guard,
        previous_home,
        previous_test,
        _home: home,
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        // SAFETY: `_guard` is still held; fields drop only after this impl returns.
        unsafe {
            restore_var("HOME", self.previous_home.take());
            restore_var("WAME_TEST", self.previous_test.take());
        }
    }
}

/// Restores one environment variable.
///
/// # Safety
///
/// The caller must hold `ENV_LOCK` so no other test in this process reads or
/// writes the same variable while it is being replaced.
unsafe fn restore_var(key: &str, previous: Option<OsString>) {
    match previous {
        Some(value) => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::set_var(key, value) }
        }
        None => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::remove_var(key) }
        }
    }
}

fn readme() -> String {
    let _env = isolate_process_env();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("README.md");
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn h2_titles(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("## "))
        .filter(|title| !title.starts_with('#'))
        .map(str::trim_end)
        .collect()
}

fn section<'a>(text: &'a str, heading: &str) -> &'a str {
    let marker = format!("\n## {heading}\n");
    let start = text
        .find(&marker)
        .unwrap_or_else(|| panic!("missing heading {heading:?}"));
    let body = &text[start + marker.len()..];
    match body.find("\n## ") {
        Some(end) => &body[..end],
        None => body,
    }
}

fn assert_in_order(haystack: &str, needles: &[&str]) {
    let mut from = 0;
    for needle in needles {
        let Some(rel) = haystack[from..].find(needle) else {
            panic!("{needle:?} missing at or after byte {from}");
        };
        from += rel + needle.len();
    }
}

#[test]
fn readme_has_the_three_fr030_headings() {
    let text = readme();
    let titles = h2_titles(&text);
    for heading in REQUIRED_H2 {
        let count = titles.iter().filter(|title| **title == heading).count();
        assert_eq!(
            count, 1,
            "heading {heading:?} occurred {count} times; h2 titles: {titles:?}"
        );
    }
}

#[test]
fn readme_links_the_latest_installer() {
    let text = readme();
    let install = section(&text, "Install with the .pkg");
    assert_in_order(install, &INSTALL_IN_ORDER);
}

#[test]
fn readme_documents_uninstall_commands() {
    let text = readme();
    let uninstall = section(&text, "Uninstall");
    assert_in_order(uninstall, &UNINSTALL_IN_ORDER);
}

#[test]
fn readme_documents_releases_and_the_signing_identity() {
    let text = readme();
    let releases = section(&text, "Releases");
    assert_in_order(releases, &RELEASES_IN_ORDER);
}

#[test]
fn readme_points_the_menu_bar_at_the_installed_app() {
    let text = readme();
    assert!(!text.contains(GONE), "README still contains {GONE:?}");
    let menu = section(&text, "Menu-bar app");
    assert!(
        menu.contains("/Applications/Wame.app"),
        "menu-bar section does not name the installed app"
    );
    assert!(
        menu.contains("cargo build --release -p wame -p wame-tray"),
        "menu-bar section dropped the developer build note"
    );
    assert!(
        !menu.contains(GONE),
        "menu-bar section still contains {GONE:?}"
    );
}
