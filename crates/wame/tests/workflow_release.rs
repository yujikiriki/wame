//! Text checks for `.github/workflows/release.yml`.
//!
//! Expected phrases come from `specs/003-wame-installer/contracts/release-pipeline.md`
//! and FR-003 / FR-019–FR-022. `uses:` pins go through `support::repo_files`.
//! `if: always()` is matched on the file text: after a `- run: |` block the
//! structural helper swallows a sibling `if:`.

#[allow(dead_code)]
mod support;

use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use support::repo_files::{is_pinned_sha, jobs_without_permissions, read_repo_file, uses_lines};
use tempfile::TempDir;

const WORKFLOW_PATH: &str = ".github/workflows/release.yml";
const SECRET_MISSING: &str = "MACOS_CERT_P12 secret missing; not publishing";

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
    // variables before that guard is released. Integration tests in this
    // binary are the only code that takes the lock.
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
unsafe fn restore_var(name: &str, previous: Option<OsString>) {
    match previous {
        Some(value) => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::set_var(name, value) }
        }
        None => {
            // SAFETY: caller holds `ENV_LOCK` for this variable.
            unsafe { std::env::remove_var(name) }
        }
    }
}

fn workflow() -> String {
    read_repo_file(WORKFLOW_PATH)
}

fn line_no(yaml: &str, needle: &str) -> usize {
    yaml.lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("missing {needle:?}"))
        + 1
}

fn top_level_section(yaml: &str, key: &str) -> String {
    let header = format!("{key}:");
    let lines: Vec<&str> = yaml.lines().collect();
    let start = lines
        .iter()
        .position(|line| *line == header || line.starts_with(&format!("{header} ")))
        .unwrap_or_else(|| panic!("missing top-level {key}"));
    let mut end = lines.len();
    for (offset, line) in lines[start + 1..].iter().enumerate() {
        if line.is_empty() || line.starts_with('#') || line.starts_with([' ', '\t']) {
            continue;
        }
        end = start + 1 + offset;
        break;
    }
    lines[start..end].join("\n")
}

fn permission_entries(section: &str) -> Vec<(String, String)> {
    section
        .lines()
        .skip(1)
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let (key, value) = trimmed.split_once(':')?;
            Some((key.to_string(), value.trim().to_string()))
        })
        .collect()
}

fn workflow_steps(yaml: &str) -> Vec<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let steps_at = lines
        .iter()
        .position(|line| line.trim() == "steps:")
        .expect("workflow has no steps:");
    let mut step_indent = None;
    for line in &lines[steps_at + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        assert!(
            trimmed.starts_with("- "),
            "the first step is not a sequence item: {line:?}"
        );
        step_indent = Some(line.len() - trimmed.len());
        break;
    }
    let step_indent = step_indent.expect("workflow has no steps");
    let dash = format!("{}- ", " ".repeat(step_indent));
    let mut steps = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in &lines[steps_at + 1..] {
        if line.starts_with(&dash) {
            if let Some(buf) = current.take() {
                steps.push(buf.join("\n"));
            }
            current = Some(vec![*line]);
            continue;
        }
        let Some(buf) = current.as_mut() else {
            continue;
        };
        if !line.is_empty() {
            let indent = line.len() - line.trim_start().len();
            if indent < step_indent && !line.trim().starts_with('#') {
                break;
            }
        }
        buf.push(line);
    }
    if let Some(buf) = current {
        steps.push(buf.join("\n"));
    }
    assert!(!steps.is_empty(), "workflow has no steps");
    steps
}

fn step_with(steps: &[String], needle: &str) -> String {
    steps
        .iter()
        .find(|step| step.contains(needle))
        .unwrap_or_else(|| panic!("no step contains {needle:?}"))
        .clone()
}

fn version_comment(line: &str) -> bool {
    let Some((_, comment)) = line.split_once('#') else {
        return false;
    };
    let comment = comment.trim();
    let Some(rest) = comment.strip_prefix('v') else {
        return false;
    };
    rest.chars().next().is_some_and(|ch| ch.is_ascii_digit())
}

fn names_cli_binary(step: &str) -> bool {
    step.match_indices("MacOS/wame").any(|(index, matched)| {
        let rest = &step[index + matched.len()..];
        !rest.starts_with("-tray")
    })
}

/// Bodies of `run:` keys. `uses:`, `with:`, and `env:` lines are not included.
fn run_scripts(yaml: &str) -> Vec<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let mut scripts = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let Some(rest) = trimmed.strip_prefix("run:") else {
            index += 1;
            continue;
        };
        let rest = rest.trim();
        let block = rest.starts_with('|') || rest.starts_with('>');
        if !block {
            scripts.push(rest.to_string());
            index += 1;
            continue;
        }
        index += 1;
        let mut body = Vec::new();
        while index < lines.len() {
            let next = lines[index];
            if next.trim().is_empty() {
                body.push(next);
                index += 1;
                continue;
            }
            let next_indent = next.len() - next.trim_start().len();
            if next_indent <= indent {
                break;
            }
            body.push(next);
            index += 1;
        }
        scripts.push(body.join("\n"));
    }
    scripts
}

#[test]
fn release_triggers_only_on_push_tags_v() {
    let _env = isolate_process_env();
    let on = top_level_section(&workflow(), "on");
    assert!(on.contains("push:"), "on:\n{on}");
    assert!(
        on.contains("tags: ['v*']"),
        "tags filter must be the v* glob from the contract, on:\n{on}"
    );
    for other in [
        "pull_request",
        "workflow_dispatch",
        "workflow_call",
        "schedule",
        "branches:",
        "paths:",
    ] {
        assert!(
            !on.contains(other),
            "unexpected trigger {other} in on:\n{on}"
        );
    }
}

#[test]
fn release_permissions_are_contents_write() {
    let _env = isolate_process_env();
    let yaml = workflow();
    assert!(
        jobs_without_permissions(&yaml).is_empty(),
        "jobs missing permissions: {:?}",
        jobs_without_permissions(&yaml)
    );
    assert_eq!(
        permission_entries(&top_level_section(&yaml, "permissions")),
        vec![("contents".to_string(), "write".to_string())]
    );
}

#[test]
fn release_job_runs_on_macos_14() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let runs_on: Vec<_> = yaml
        .lines()
        .filter(|line| line.contains("runs-on:"))
        .map(str::trim)
        .collect();
    assert_eq!(runs_on, vec!["runs-on: macos-14"]);
}

#[test]
fn third_party_actions_are_pinned_and_checkout_drops_credentials() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let mut pinned = 0;
    let mut saw_checkout = false;
    for (line_no, action, git_ref) in uses_lines(&yaml) {
        if git_ref.is_empty()
            || action.starts_with("./")
            || action.starts_with("$/")
            || action.starts_with("docker://")
        {
            continue;
        }
        assert!(
            is_pinned_sha(&git_ref),
            "line {line_no}: {action}@{git_ref} is not a 40-hex commit"
        );
        let source = yaml.lines().nth(line_no - 1).expect("uses line");
        assert!(
            version_comment(source),
            "line {line_no} pin is missing a # vX.Y.Z comment: {source}"
        );
        pinned += 1;
        if action == "actions/checkout" {
            saw_checkout = true;
        }
    }
    assert!(pinned >= 1, "no third-party action is pinned");
    assert!(saw_checkout, "missing actions/checkout");
    let checkout = step_with(&workflow_steps(&yaml), "actions/checkout");
    assert!(
        checkout.contains("persist-credentials: false"),
        "checkout must not persist credentials:\n{checkout}"
    );
}

#[test]
fn release_steps_follow_the_contract_order() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let anchors = [
        "runs-on: macos-14",
        "actions/checkout@",
        "persist-credentials: false",
        "GITHUB_REF_NAME#v",
        SECRET_MISSING,
        "cargo-deny",
        "scripts/gate.sh",
        "rustup target add",
        "security create-keychain",
        "scripts/package.sh",
        "lipo -archs",
        "shasum -a 256",
        "gh release create",
        "if: always()",
        "security delete-keychain",
    ];
    let mut previous = 0;
    for anchor in anchors {
        let line = line_no(&yaml, anchor);
        assert!(
            line > previous,
            "{anchor:?} on line {line} is not after line {previous}"
        );
        previous = line;
    }
}

#[test]
fn tag_is_compared_with_the_cargo_version_before_build() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let step = step_with(&workflow_steps(&yaml), "cargo metadata");
    assert!(
        step.contains("GITHUB_REF_NAME#v"),
        "version check must strip the v prefix:\n{step}"
    );
    assert!(step.contains("cargo metadata"), "{step}");
    assert!(
        step.lines().any(|line| {
            line.contains("$tag")
                && line.contains("$version")
                && (line.contains("!=") || line.contains("-ne"))
        }),
        "must compare the stripped tag with the cargo version:\n{step}"
    );
    assert!(
        step.lines().any(|line| {
            (line.contains("echo") || line.contains("printf"))
                && (line.contains("$tag") || line.contains("${tag}"))
                && (line.contains("$version") || line.contains("${version}"))
        }),
        "failure must print both values:\n{step}"
    );
    assert!(step.contains("exit 1"), "{step}");
    assert!(line_no(&yaml, "cargo metadata") < line_no(&yaml, "scripts/package.sh"));
    assert!(line_no(&yaml, "cargo metadata") < line_no(&yaml, "gh release create"));
}

#[test]
fn missing_certificate_fails_before_publish() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let step = step_with(&workflow_steps(&yaml), SECRET_MISSING);
    assert!(
        step.contains("[ -z "),
        "must treat an empty MACOS_CERT_P12 as missing:\n{step}"
    );
    assert!(step.contains("exit 1"), "{step}");
    assert!(line_no(&yaml, SECRET_MISSING) < line_no(&yaml, "gh release create"));
    assert!(line_no(&yaml, SECRET_MISSING) < line_no(&yaml, "scripts/package.sh"));
}

#[test]
fn gate_installs_pinned_cargo_deny_and_adds_both_targets() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let deny = step_with(&workflow_steps(&yaml), "cargo-deny");
    assert!(
        deny.contains("--version 0.22.2"),
        "cargo-deny must be pinned to 0.22.2:\n{deny}"
    );
    assert!(deny.contains("--locked"), "{deny}");
    let targets = step_with(&workflow_steps(&yaml), "rustup target add");
    assert!(targets.contains("aarch64-apple-darwin"), "{targets}");
    assert!(targets.contains("x86_64-apple-darwin"), "{targets}");
    assert!(line_no(&yaml, "cargo-deny") < line_no(&yaml, "scripts/gate.sh"));
    assert!(line_no(&yaml, "scripts/gate.sh") < line_no(&yaml, "rustup target add"));
    assert!(line_no(&yaml, "rustup target add") < line_no(&yaml, "scripts/package.sh"));
}

#[test]
fn temporary_keychain_imports_the_certificate_before_packaging() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let step = step_with(&workflow_steps(&yaml), "security create-keychain");
    for needle in [
        "security import",
        "-T /usr/bin/codesign",
        "set-key-partition-list",
        "list-keychains",
        "MACOS_CERT_P12",
        "MACOS_CERT_PASSWORD",
        "base64",
    ] {
        assert!(
            step.contains(needle),
            "keychain step missing {needle}:\n{step}"
        );
    }
    let partition = step
        .lines()
        .find(|line| line.contains("set-key-partition-list"))
        .expect("set-key-partition-list");
    assert!(
        partition.contains("-S apple-tool:,apple:,codesign:"),
        "{partition}"
    );
    assert!(
        step.lines().any(|line| {
            line.contains("list-keychains")
                && line.contains("-s")
                && (line.contains("$existing") || line.contains("$(security list-keychains"))
        }),
        "search list must keep the keychains that were already there:\n{step}"
    );
    assert!(line_no(&yaml, "security create-keychain") < line_no(&yaml, "scripts/package.sh"));
}

#[test]
fn developer_id_settings_are_applied_only_when_present() {
    let _env = isolate_process_env();
    let steps = workflow_steps(&workflow());
    let step = step_with(&steps, "DEVELOPER_ID=1");
    let set_at = step.find("DEVELOPER_ID=1").expect("DEVELOPER_ID=1");
    assert!(
        step[..set_at].contains("-n "),
        "DEVELOPER_ID=1 must sit inside a non-empty secret check:\n{step}"
    );
    for needle in [
        "DEVELOPER_ID_APP_P12",
        "DEVELOPER_ID_INSTALLER_P12",
        "DEVELOPER_ID_PASSWORD",
        "NOTARY_APPLE_ID",
        "NOTARY_TEAM_ID",
        "NOTARY_PASSWORD",
        "INSTALLER_IDENTITY",
        "NOTARY_PROFILE",
        "SIGN_IDENTITY",
    ] {
        assert!(
            step.contains(needle),
            "developer id path missing {needle}:\n{step}"
        );
    }
}

#[test]
fn lipo_archs_checks_both_binaries_for_both_architectures() {
    let _env = isolate_process_env();
    let step = step_with(&workflow_steps(&workflow()), "lipo -archs");
    assert!(
        names_cli_binary(&step),
        "lipo step must name Contents/MacOS/wame, not only wame-tray:\n{step}"
    );
    assert!(
        step.contains("MacOS/wame-tray"),
        "lipo step must name the tray binary:\n{step}"
    );
    assert!(step.contains("x86_64"), "{step}");
    assert!(step.contains("arm64"), "{step}");
    assert!(
        !step.contains("= \"x86_64 arm64\"") && !step.contains("= \"arm64 x86_64\""),
        "arch check must accept either order:\n{step}"
    );
}

#[test]
fn checksums_name_both_packages() {
    let _env = isolate_process_env();
    let step = step_with(&workflow_steps(&workflow()), "shasum -a 256");
    assert!(step.contains("cd dist"), "{step}");
    assert!(step.contains("Wame.pkg"), "{step}");
    assert!(
        step.contains("Wame-${version}.pkg") || step.contains("Wame-$version.pkg"),
        "checksum must cover the versioned package:\n{step}"
    );
    assert!(
        step.contains("> SHA256SUMS"),
        "checksum file must be SHA256SUMS:\n{step}"
    );
}

#[test]
fn gh_release_create_names_the_three_assets() {
    let _env = isolate_process_env();
    let step = step_with(&workflow_steps(&workflow()), "gh release create");
    assert!(step.contains("GH_TOKEN"), "{step}");
    assert!(step.contains("github.token"), "{step}");
    assert!(
        step.contains("\"$GITHUB_REF_NAME\"") || step.contains("$GITHUB_REF_NAME"),
        "{step}"
    );
    assert!(step.contains("Wame.pkg"), "{step}");
    assert!(
        step.contains("Wame-${version}.pkg") || step.contains("Wame-$version.pkg"),
        "publish must upload the versioned package:\n{step}"
    );
    assert!(step.contains("SHA256SUMS"), "{step}");
    assert!(step.contains("--title"), "{step}");
    assert!(step.contains("--generate-notes"), "{step}");
}

#[test]
fn keychain_is_deleted_with_if_always() {
    let _env = isolate_process_env();
    let yaml = workflow();
    // Plain text: the structural helper drops `if:` after a `|` run block.
    assert!(
        yaml.contains("if: always()"),
        "keychain cleanup must be if: always()"
    );
    let step = step_with(&workflow_steps(&yaml), "security delete-keychain");
    assert!(
        step.contains("if: always()"),
        "delete-keychain must be the always() step:\n{step}"
    );
    assert!(line_no(&yaml, "gh release create") < line_no(&yaml, "if: always()"));
    assert!(line_no(&yaml, "if: always()") < line_no(&yaml, "security delete-keychain"));
}

#[test]
fn run_scripts_do_not_interpolate_github_expressions() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let scripts = run_scripts(&yaml);
    assert!(!scripts.is_empty(), "workflow has no run steps");
    for script in &scripts {
        assert!(
            !script.contains("${{"),
            "a run block must receive secrets through env, not an expression:\n{script}"
        );
    }
}

#[test]
fn self_signed_identity_is_trusted_and_ad_hoc_is_refused() {
    let _env = isolate_process_env();
    let yaml = workflow();
    let steps = workflow_steps(&yaml);
    let keychain = step_with(&steps, "security create-keychain");
    assert!(
        keychain.contains("security find-certificate -c \"wame Local Signing\""),
        "{keychain}"
    );
    assert!(
        keychain.contains("security add-trusted-cert -d -r trustRoot -p codeSign"),
        "{keychain}"
    );
    assert!(
        keychain.contains("find-identity -v -p codesigning"),
        "{keychain}"
    );
    assert!(
        keychain.contains("grep -F '\"wame Local Signing\"'"),
        "{keychain}"
    );
    assert!(
        keychain.contains("signing identity 'wame Local Signing' not usable; not publishing"),
        "{keychain}"
    );
    assert!(
        keychain.contains("SIGN_IDENTITY=wame Local Signing"),
        "{keychain}"
    );
    let guard = step_with(&steps, "Signature=adhoc");
    assert!(guard.contains("codesign -dvv"), "{guard}");
    assert!(guard.contains("Authority=wame Local Signing"), "{guard}");
    assert!(guard.contains("DEVELOPER_ID"), "{guard}");
    let package = line_no(&yaml, "scripts/package.sh");
    let guard_line = line_no(&yaml, "Signature=adhoc");
    let publish = line_no(&yaml, "gh release create");
    assert!(
        package < guard_line && guard_line < publish,
        "ad-hoc guard on line {guard_line} is not between package.sh ({package}) and publish ({publish})"
    );
}

#[test]
fn notary_profile_uses_the_temporary_keychain() {
    let _env = isolate_process_env();
    let step = step_with(&workflow_steps(&workflow()), "store-credentials");
    let store_at = step.find("store-credentials").expect("store-credentials");
    let default_at = step
        .find("default-keychain")
        .expect("default-keychain before store-credentials");
    assert!(
        default_at < store_at,
        "default-keychain must be set before notarytool store-credentials:\n{step}"
    );
}
