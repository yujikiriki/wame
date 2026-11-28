//! Workspace and dependency guarantees for the two-package split.
//!
//! Oracles are the literals in this file (member paths, rust-versions, gate
//! commands, macOS target triples). Manifests, `deny.toml`, and the bench
//! sources are inputs, not the source of the expected values.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value as Json;
use toml::Value as Toml;

const MEMBERS: &[&str] = &["crates/wame", "crates/wame-tray"];
const DEFAULT_MEMBERS: &[&str] = &["crates/wame"];
const WAME_RUST_VERSION: &str = "1.89";
const TRAY_RUST_VERSION: &str = "1.92";
const MACOS_TARGETS: &[&str] = &["aarch64-apple-darwin", "x86_64-apple-darwin"];
const GATE_COMMANDS: &[&str] = &[
    "cargo fmt --all --check",
    "cargo clippy --workspace --all-targets -- -D warnings",
    "cargo test --workspace",
    "cargo deny check bans licenses",
];
const DEPENDENCY_TABLES: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

#[test]
fn workspace_has_exactly_the_cli_and_tray_packages() {
    let doc = read_toml(&workspace_root().join("Cargo.toml"));
    ok(check_members(&doc));
}

#[test]
fn cli_stays_on_rust_1_89_and_tray_on_1_92() {
    let root = workspace_root();
    let wame = read_toml(&root.join("crates/wame/Cargo.toml"));
    let tray = read_toml(&root.join("crates/wame-tray/Cargo.toml"));
    ok(check_rust_version(&wame, WAME_RUST_VERSION));
    ok(check_rust_version(&tray, TRAY_RUST_VERSION));
}

#[test]
fn tray_manifest_does_not_depend_on_wame() {
    let tray = read_toml(&workspace_root().join("crates/wame-tray/Cargo.toml"));
    ok(check_no_wame_dependency(&tray));
}

#[test]
fn gate_checks_both_packages_and_licenses() {
    let path = workspace_root().join("scripts/gate.sh");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    ok(check_gate_commands(&text));
}

#[test]
fn deny_graph_targets_are_only_the_two_macos_triples() {
    let doc = read_toml(&workspace_root().join("deny.toml"));
    ok(check_deny_targets(&doc));
}

#[test]
fn bench_scratch_directories_stay_in_cargo_target_tmpdir() {
    let files = bench_sources(&workspace_root());
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    ok(check_bench_sources(&borrowed));
}

#[test]
fn tray_dependency_closure_has_no_banned_or_wame_crate() {
    let root = workspace_root();
    let tray = read_toml(&root.join("crates/wame-tray/Cargo.toml"));
    let deny = read_toml(&root.join("deny.toml"));
    let direct = unconditional_dep_names(&tray).unwrap_or_else(|err| panic!("{err}"));
    let banned = banned_crates(&deny).unwrap_or_else(|err| panic!("{err}"));
    let closure = tray_closure(&cargo_metadata(&root)).unwrap_or_else(|err| panic!("{err}"));
    ok(check_closure(&closure, &direct, &banned));
}

#[test]
fn broken_member_lists_are_rejected() {
    err_contains(
        "extra member",
        check_members(&parse_toml_str(
            r#"
            [workspace]
            members = ["crates/wame", "crates/wame-tray", "crates/extra"]
            default-members = ["crates/wame"]
            "#,
        )),
        "crates/extra",
    );
    err_contains(
        "tray as a default member",
        check_members(&parse_toml_str(
            r#"
            [workspace]
            members = ["crates/wame", "crates/wame-tray"]
            default-members = ["crates/wame", "crates/wame-tray"]
            "#,
        )),
        "default-members",
    );
    err_contains(
        "missing default members",
        check_members(&parse_toml_str(
            r#"
            [workspace]
            members = ["crates/wame", "crates/wame-tray"]
            "#,
        )),
        "default-members",
    );
}

#[test]
fn drifted_rust_versions_are_rejected() {
    err_contains(
        "cli rust-version",
        check_rust_version(
            &parse_toml_str(
                r#"
                [package]
                name = "wame"
                rust-version = "1.88"
                "#,
            ),
            WAME_RUST_VERSION,
        ),
        "1.88",
    );
    err_contains(
        "inherited rust-version",
        check_rust_version(
            &parse_toml_str(
                r#"
                [package]
                name = "wame-tray"
                rust-version.workspace = true
                "#,
            ),
            TRAY_RUST_VERSION,
        ),
        "rust-version",
    );
}

#[test]
fn every_dependency_table_rejects_a_crate_named_wame() {
    let documents = [
        ("[dependencies]", "[dependencies]\nwame = \"0.1\"\n"),
        ("[dev-dependencies]", "[dev-dependencies]\nwame = \"0.1\"\n"),
        (
            "[build-dependencies]",
            "[build-dependencies]\nwame = \"0.1\"\n",
        ),
        (
            "renamed package",
            "[dependencies]\ncli = { package = \"wame\", path = \"../wame\" }\n",
        ),
        (
            "target-specific",
            "[target.'cfg(target_os = \"macos\")'.dependencies]\nwame = { path = \"../wame\" }\n",
        ),
    ];
    for (label, text) in documents {
        err_contains(
            label,
            check_no_wame_dependency(&parse_toml_str(text)),
            "dependency named wame",
        );
    }
    ok(check_no_wame_dependency(&parse_toml_str(
        "[dependencies]\nserde = { package = \"serde\", version = \"1\" }\n",
    )));
}

#[test]
fn gate_and_deny_targets_reject_a_narrower_policy() {
    let mut gate = GATE_COMMANDS.join("\n");
    gate = gate.replace("cargo deny check bans licenses", "cargo deny check bans");
    err_contains(
        "gate licenses",
        check_gate_commands(&gate),
        "cargo deny check bans licenses",
    );

    err_contains(
        "linux target",
        check_deny_targets(&parse_toml_str(
            r#"
            [graph]
            targets = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]
            "#,
        )),
        "x86_64-unknown-linux-gnu",
    );
    err_contains(
        "missing targets",
        check_deny_targets(&parse_toml_str("[graph]\n")),
        "graph.targets",
    );
}

#[test]
fn bench_scratch_outside_the_build_directory_is_rejected() {
    err_contains(
        "manifest dir",
        check_bench_sources(&[(
            "search.rs",
            "fn scratch() { env!(\"CARGO_MANIFEST_DIR\"); }\n",
        )]),
        "CARGO_MANIFEST_DIR",
    );
    err_contains(
        "scratch without tmpdir",
        check_bench_sources(&[(
            "sync.rs",
            "fn scratch() { let _root = \"/tmp/scratch\"; }\n",
        )]),
        "CARGO_TARGET_TMPDIR",
    );
    err_contains(
        "no scratch function",
        check_bench_sources(&[("search.rs", "fn bench() {}\n")]),
        "no scratch()",
    );
}

#[test]
fn closure_checks_reject_a_banned_crate_the_cli_package_and_a_shallow_graph() {
    let direct = names(&["serde"]);
    let banned = names(&["reqwest"]);
    err_contains(
        "banned crate",
        check_closure(&names(&["wame-tray", "serde", "reqwest"]), &direct, &banned),
        "reqwest",
    );
    err_contains(
        "links wame",
        check_closure(
            &names(&["wame-tray", "serde", "wame", "libc"]),
            &direct,
            &banned,
        ),
        "links the wame crate",
    );
    err_contains(
        "no transitive crate",
        check_closure(&names(&["wame-tray", "serde"]), &direct, &BTreeSet::new()),
        "transitive",
    );
    ok(check_closure(
        &names(&["wame-tray", "serde", "serde_core"]),
        &direct,
        &banned,
    ));
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|err| panic!("workspace root: {err}"))
}

fn read_toml(path: &Path) -> Toml {
    let text =
        fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    toml::from_str(&text).unwrap_or_else(|err| panic!("parse {}: {err}", path.display()))
}

fn parse_toml_str(text: &str) -> Toml {
    toml::from_str(text).unwrap_or_else(|err| panic!("parse toml: {err}"))
}

fn ok(result: Result<(), String>) {
    if let Err(error) = result {
        panic!("{error}");
    }
}

fn err_contains(label: &str, result: Result<(), String>, needle: &str) {
    match result {
        Ok(()) => panic!("{label}: expected failure mentioning {needle}"),
        Err(error) => assert!(
            error.contains(needle),
            "{label}: error {error:?} does not mention {needle}"
        ),
    }
}

fn names(items: &[&str]) -> BTreeSet<String> {
    items.iter().copied().map(str::to_string).collect()
}

fn check_members(doc: &Toml) -> Result<(), String> {
    let workspace = doc
        .get("workspace")
        .and_then(Toml::as_table)
        .ok_or_else(|| "[workspace] table missing".to_string())?;
    let members = string_array(workspace, "members")?;
    if !same_strings(&members, MEMBERS) {
        return Err(format!(
            "members are {members:?}, expected exactly {MEMBERS:?}"
        ));
    }
    let default_members = string_array(workspace, "default-members")?;
    if !same_strings(&default_members, DEFAULT_MEMBERS) {
        return Err(format!(
            "default-members are {default_members:?}, expected exactly {DEFAULT_MEMBERS:?}"
        ));
    }
    Ok(())
}

fn same_strings(got: &[&str], expected: &[&str]) -> bool {
    let mut got = got.to_vec();
    let mut expected = expected.to_vec();
    got.sort_unstable();
    expected.sort_unstable();
    got == expected
}

fn string_array<'a>(table: &'a toml::Table, key: &str) -> Result<Vec<&'a str>, String> {
    let value = table.get(key).ok_or_else(|| format!("{key} is missing"))?;
    let array = value
        .as_array()
        .ok_or_else(|| format!("{key} is not an array"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .ok_or_else(|| format!("{key} item is not a string"))
        })
        .collect()
}

fn check_rust_version(doc: &Toml, expected: &str) -> Result<(), String> {
    let got = doc
        .get("package")
        .and_then(Toml::as_table)
        .ok_or_else(|| "[package] table missing".to_string())?
        .get("rust-version")
        .and_then(Toml::as_str)
        .ok_or_else(|| "package.rust-version is not a string".to_string())?;
    if got == expected {
        Ok(())
    } else {
        Err(format!("rust-version is {got}, expected {expected}"))
    }
}

fn check_no_wame_dependency(doc: &Toml) -> Result<(), String> {
    walk_dependencies(doc, "")
}

fn walk_dependencies(value: &Toml, path: &str) -> Result<(), String> {
    if let Some(table) = value.as_table() {
        for (key, child) in table {
            let child_path = if path.is_empty() {
                format!("{key}.")
            } else {
                format!("{path}{key}.")
            };
            if DEPENDENCY_TABLES.contains(&key.as_str()) {
                let deps = child
                    .as_table()
                    .ok_or_else(|| format!("{path}{key} is not a table"))?;
                for (dep_key, spec) in deps {
                    let package = spec
                        .as_table()
                        .and_then(|table| table.get("package"))
                        .and_then(Toml::as_str);
                    if dep_key == "wame" || package == Some("wame") {
                        return Err(format!("dependency named wame at {path}{key}.{dep_key}"));
                    }
                }
            }
            walk_dependencies(child, &child_path)?;
        }
    } else if let Some(items) = value.as_array() {
        for item in items {
            walk_dependencies(item, path)?;
        }
    }
    Ok(())
}

fn check_gate_commands(text: &str) -> Result<(), String> {
    let lines: BTreeSet<&str> = text.lines().map(str::trim).collect();
    let missing: Vec<&str> = GATE_COMMANDS
        .iter()
        .copied()
        .filter(|command| !lines.contains(command))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "scripts/gate.sh is missing: {}",
            missing.join("; ")
        ))
    }
}

fn check_deny_targets(doc: &Toml) -> Result<(), String> {
    let targets = doc
        .get("graph")
        .and_then(|graph| graph.get("targets"))
        .ok_or_else(|| "graph.targets is missing".to_string())?;
    let got = string_array_value(targets, "graph.targets")?;
    if got == MACOS_TARGETS {
        Ok(())
    } else {
        Err(format!(
            "graph.targets is {got:?}, expected exactly {MACOS_TARGETS:?}"
        ))
    }
}

fn string_array_value<'a>(value: &'a Toml, label: &str) -> Result<Vec<&'a str>, String> {
    let array = value
        .as_array()
        .ok_or_else(|| format!("{label} is not an array"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .ok_or_else(|| format!("{label} item is not a string"))
        })
        .collect()
}

fn check_bench_sources(files: &[(&str, &str)]) -> Result<(), String> {
    if files.is_empty() {
        return Err("crates/wame/benches has no Rust sources".to_string());
    }
    let mut scratches = 0usize;
    for (name, source) in files {
        if source.contains("CARGO_MANIFEST_DIR") {
            return Err(format!("{name} contains CARGO_MANIFEST_DIR"));
        }
        let bodies = scratch_bodies(source)?;
        for body in &bodies {
            if !body.contains("CARGO_TARGET_TMPDIR") {
                return Err(format!("{name} scratch() does not use CARGO_TARGET_TMPDIR"));
            }
        }
        scratches += bodies.len();
    }
    if scratches == 0 {
        return Err("crates/wame/benches defines no scratch()".to_string());
    }
    Ok(())
}

fn scratch_bodies(source: &str) -> Result<Vec<&str>, String> {
    let mut bodies = Vec::new();
    let mut offset = 0;
    while let Some(rel) = source[offset..].find("fn scratch") {
        let start = offset + rel;
        let after_name = start + "fn scratch".len();
        let rest = source[after_name..].trim_start();
        let skipped = source[after_name..].len() - rest.len();
        if !rest.starts_with('(') {
            offset = after_name;
            continue;
        }
        let header = after_name + skipped;
        let open_rel = source[header..]
            .find('{')
            .ok_or_else(|| "scratch() has no body".to_string())?;
        let open = header + open_rel;
        let mut depth = 0i32;
        let mut end = None;
        for (index, ch) in source[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + index + ch.len_utf8());
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end.ok_or_else(|| "scratch() body is unclosed".to_string())?;
        bodies.push(&source[open..end]);
        offset = end;
    }
    Ok(bodies)
}

fn bench_sources(root: &Path) -> Vec<(String, String)> {
    let dir = root.join("crates/wame/benches");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|err| panic!("read {} entry: {err}", dir.display()))
                .path()
        })
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|file_name| file_name.to_str())
                .unwrap_or("bench.rs")
                .to_string();
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            (name, source)
        })
        .collect()
}

fn unconditional_dep_names(doc: &Toml) -> Result<BTreeSet<String>, String> {
    let table = doc
        .as_table()
        .ok_or_else(|| "manifest is not a table".to_string())?;
    let mut names = BTreeSet::new();
    for key in DEPENDENCY_TABLES {
        let Some(child) = table.get(*key) else {
            continue;
        };
        let deps = child
            .as_table()
            .ok_or_else(|| format!("{key} is not a table"))?;
        for (dep_key, spec) in deps {
            let optional = spec
                .as_table()
                .and_then(|dep| dep.get("optional"))
                .and_then(Toml::as_bool)
                == Some(true);
            if optional {
                continue;
            }
            names.insert(dependency_crate_name(dep_key, spec));
        }
    }
    if names.is_empty() {
        return Err("wame-tray manifest declares no dependencies".to_string());
    }
    Ok(names)
}

fn dependency_crate_name(key: &str, spec: &Toml) -> String {
    spec.as_table()
        .and_then(|table| table.get("package"))
        .and_then(Toml::as_str)
        .unwrap_or(key)
        .to_string()
}

fn banned_crates(doc: &Toml) -> Result<BTreeSet<String>, String> {
    let deny = doc
        .get("bans")
        .and_then(|bans| bans.get("deny"))
        .ok_or_else(|| "deny.toml is missing [bans].deny".to_string())?;
    let entries = deny
        .as_array()
        .ok_or_else(|| "[bans].deny is not an array".to_string())?;
    let mut names = BTreeSet::new();
    for entry in entries {
        let name = if let Some(name) = entry.as_str() {
            name
        } else if let Some(table) = entry.as_table() {
            table
                .get("crate")
                .and_then(Toml::as_str)
                .ok_or_else(|| "deny entry is missing crate".to_string())?
        } else {
            return Err("deny entry is not a string or a table".to_string());
        };
        names.insert(name.to_string());
    }
    Ok(names)
}

fn check_closure(
    closure: &BTreeSet<String>,
    direct: &BTreeSet<String>,
    banned: &BTreeSet<String>,
) -> Result<(), String> {
    if closure.contains("wame") {
        return Err("wame-tray resolved closure links the wame crate".to_string());
    }
    let hits: Vec<&String> = closure.intersection(banned).collect();
    if !hits.is_empty() {
        return Err(format!(
            "wame-tray resolved closure contains banned crates: {hits:?}"
        ));
    }
    let missing: Vec<&String> = direct.difference(closure).collect();
    if !missing.is_empty() {
        return Err(format!(
            "resolved closure is missing manifest dependencies: {missing:?}"
        ));
    }
    let transitive = closure
        .iter()
        .any(|name| name != "wame-tray" && !direct.contains(name));
    if !transitive {
        return Err("wame-tray resolved closure has no transitive dependency".to_string());
    }
    Ok(())
}

fn cargo_metadata(root: &Path) -> Json {
    let target_dir = tempfile::tempdir().unwrap_or_else(|err| panic!("metadata target dir: {err}"));
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            // Never rewrite Cargo.lock from a test.
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            "aarch64-apple-darwin",
        ])
        .current_dir(root)
        .env("CARGO_TARGET_DIR", target_dir.path())
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .unwrap_or_else(|err| panic!("spawn cargo metadata: {err}"));
    if !output.status.success() {
        panic!(
            "cargo metadata exited {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| panic!("metadata json: {err}"))
}

fn tray_closure(metadata: &Json) -> Result<BTreeSet<String>, String> {
    let packages = metadata
        .get("packages")
        .and_then(Json::as_array)
        .ok_or_else(|| "metadata packages missing".to_string())?;
    let mut id_to_name = BTreeMap::new();
    let mut tray_ids = Vec::new();
    for package in packages {
        let id = json_str(package, "id")?.to_string();
        let name = json_str(package, "name")?.to_string();
        if name == "wame-tray" {
            tray_ids.push(id.clone());
        }
        id_to_name.insert(id, name);
    }
    if tray_ids.len() != 1 {
        return Err(format!(
            "expected one wame-tray package, found {}",
            tray_ids.len()
        ));
    }

    let nodes = metadata
        .get("resolve")
        .and_then(|resolve| resolve.get("nodes"))
        .and_then(Json::as_array)
        .ok_or_else(|| "metadata resolve.nodes missing".to_string())?;
    let mut edges = BTreeMap::new();
    for node in nodes {
        let id = json_str(node, "id")?.to_string();
        let deps = node
            .get("dependencies")
            .and_then(Json::as_array)
            .ok_or_else(|| format!("resolve node {id} has no dependencies array"))?;
        let mut dep_ids = Vec::with_capacity(deps.len());
        for dep in deps {
            let dep_id = dep
                .as_str()
                .ok_or_else(|| format!("resolve dependency of {id} is not a string"))?;
            dep_ids.push(dep_id.to_string());
        }
        edges.insert(id, dep_ids);
    }

    let mut seen = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut stack = tray_ids;
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let name = id_to_name
            .get(&id)
            .ok_or_else(|| format!("resolved package id has no metadata entry: {id}"))?;
        names.insert(name.clone());
        let deps = edges
            .get(&id)
            .ok_or_else(|| format!("resolved package missing from resolve.nodes: {id}"))?;
        stack.extend(deps.iter().cloned());
    }
    Ok(names)
}

fn json_str<'a>(value: &'a Json, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("metadata {key} is not a string"))
}
