//! `wa-mcp config` prints the effective configuration and file locations.
//!
//! Every run sets `HOME` on the child only. Paths are computed with
//! `cli::paths::app_dir_in`. Nothing here reads a real home directory.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use proptest::prelude::*;
use tempfile::TempDir;
use wa_mcp::cli::paths::app_dir_in;

const MESSAGES_CAP: u64 = 200;
const CHARS_CAP: u64 = 40_000;

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Report {
    document: String,
    app_dir: String,
    config: String,
    index: String,
    audit_log: String,
    source: String,
}

#[derive(Clone, Debug)]
struct Sample {
    stale_after_minutes: Option<u32>,
    reply_window_days: Option<u32>,
    mode: Option<String>,
    exclude_chats: Option<Vec<String>>,
    exclude_contacts: Option<Vec<String>>,
    allow_chats: Option<Vec<String>>,
    max_messages_per_call: Option<u64>,
    max_chars_per_call: Option<u64>,
    starter_gap_hours: Option<u32>,
    audit_enabled: Option<bool>,
    hash_queries: Option<bool>,
    override_source: bool,
}

#[derive(Debug, PartialEq)]
struct Effective {
    source_path: Option<String>,
    stale_after_minutes: i64,
    reply_window_days: i64,
    mode: String,
    exclude_chats: Vec<String>,
    exclude_contacts: Vec<String>,
    allow_chats: Vec<String>,
    max_messages_per_call: i64,
    max_chars_per_call: i64,
    starter_gap_hours: i64,
    audit_enabled: bool,
    hash_queries: bool,
}

fn command(args: &[&str]) -> Command {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.arg("config");
    cmd.args(args);
    cmd
}

fn finish(mut cmd: Command) -> Ran {
    let output = cmd.assert().get_output().clone();
    Ran {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

fn run(home: &Path, args: &[&str]) -> Ran {
    let mut cmd = command(args);
    cmd.env("HOME", home);
    finish(cmd)
}

fn config_file(home: &Path) -> PathBuf {
    app_dir_in(home).join("config.toml")
}

fn write_config(home: &Path, text: &str) -> PathBuf {
    let path = config_file(home);
    fs::create_dir_all(path.parent().expect("app dir parent")).expect("app dir");
    fs::write(&path, text).expect("write config");
    path
}

fn touch(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, b"").expect("touch");
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

/// Known WhatsApp database locations, in search order, under a temp home.
fn known_databases(home: &Path) -> [PathBuf; 3] {
    [
        home.join(
            "Library/Group Containers/group.net.whatsapp.WhatsApp.shared/ChatStorage.sqlite",
        ),
        home.join(
            "Library/Containers/com.whatsapp/Data/Library/Application Support/WhatsApp/ChatStorage.sqlite",
        ),
        home.join(
            "Library/Containers/desktop.WhatsApp/Data/Library/Application Support/WhatsApp/ChatStorage.sqlite",
        ),
    ]
}

fn parse_report(stdout: &str) -> Report {
    let marker = stdout
        .find("\napp dir: ")
        .or_else(|| stdout.starts_with("app dir: ").then_some(0))
        .unwrap_or_else(|| panic!("missing app dir line\n{stdout}"));
    let (document, rest) = if marker == 0 {
        ("", stdout)
    } else {
        (&stdout[..marker], &stdout[marker + 1..])
    };
    let mut lines = rest.lines();
    let app_dir = labeled(&mut lines, "app dir");
    let config = labeled(&mut lines, "config");
    let index = labeled(&mut lines, "index");
    let audit_log = labeled(&mut lines, "audit log");
    let mut source = labeled(&mut lines, "source");
    for line in lines {
        source.push('\n');
        source.push_str(line);
    }
    Report {
        document: document.to_string(),
        app_dir,
        config,
        index,
        audit_log,
        source,
    }
}

fn labeled(lines: &mut std::str::Lines<'_>, label: &str) -> String {
    let line = lines
        .next()
        .unwrap_or_else(|| panic!("missing {label} line"));
    let prefix = format!("{label}: ");
    assert!(
        line.starts_with(&prefix),
        "expected a `{prefix}` line, got {line}"
    );
    line[prefix.len()..].to_string()
}

fn parse_doc(document: &str) -> toml::Table {
    document
        .parse()
        .unwrap_or_else(|err| panic!("stdout is not TOML: {err}\n{document}"))
}

fn integer(doc: &toml::Table, table: &str, key: &str) -> i64 {
    field(doc, table, key)
        .as_integer()
        .unwrap_or_else(|| panic!("{table}.{key} is not an integer"))
}

fn string_at(doc: &toml::Table, table: &str, key: &str) -> String {
    field(doc, table, key)
        .as_str()
        .unwrap_or_else(|| panic!("{table}.{key} is not a string"))
        .to_string()
}

fn flag(doc: &toml::Table, table: &str, key: &str) -> bool {
    field(doc, table, key)
        .as_bool()
        .unwrap_or_else(|| panic!("{table}.{key} is not a bool"))
}

fn string_list(doc: &toml::Table, table: &str, key: &str) -> Vec<String> {
    field(doc, table, key)
        .as_array()
        .unwrap_or_else(|| panic!("{table}.{key} is not an array"))
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| panic!("{table}.{key} item is not a string"))
                .to_string()
        })
        .collect()
}

fn field<'a>(doc: &'a toml::Table, table: &str, key: &str) -> &'a toml::Value {
    doc.get(table)
        .unwrap_or_else(|| panic!("missing [{table}]"))
        .as_table()
        .unwrap_or_else(|| panic!("[{table}] is not a table"))
        .get(key)
        .unwrap_or_else(|| panic!("missing {table}.{key}"))
}

fn configured_source(doc: &toml::Table) -> Option<String> {
    let source = doc.get("source")?.as_table()?;
    source
        .get("path")
        .map(|value| value.as_str().expect("source.path string").to_string())
}

fn assert_paths(home: &Path, report: &Report) {
    let dir = app_dir_in(home);
    assert_eq!(report.app_dir, dir.display().to_string());
    assert_eq!(report.config, dir.join("config.toml").display().to_string());
    assert_eq!(report.index, dir.join("index.db").display().to_string());
    assert_eq!(
        report.audit_log,
        dir.join("audit.jsonl").display().to_string()
    );
}

fn assert_contract_defaults(doc: &toml::Table) {
    assert!(configured_source(doc).is_none(), "{doc:?}");
    assert_eq!(integer(doc, "index", "stale_after_minutes"), 10);
    assert_eq!(integer(doc, "index", "reply_window_days"), 14);
    assert_eq!(string_at(doc, "scope", "mode"), "all");
    assert!(string_list(doc, "scope", "exclude_chats").is_empty());
    assert!(string_list(doc, "scope", "exclude_contacts").is_empty());
    assert!(string_list(doc, "scope", "allow_chats").is_empty());
    assert_eq!(
        integer(doc, "limits", "max_messages_per_call"),
        MESSAGES_CAP as i64
    );
    assert_eq!(
        integer(doc, "limits", "max_chars_per_call"),
        CHARS_CAP as i64
    );
    assert_eq!(integer(doc, "stats", "starter_gap_hours"), 6);
    assert!(flag(doc, "audit", "enabled"));
    assert!(!flag(doc, "audit", "hash_queries"));
}

fn assert_success(ran: &Ran) -> Report {
    assert_eq!(ran.code, 0, "{}{}", ran.stdout, ran.stderr);
    assert!(ran.stderr.is_empty(), "{}", ran.stderr);
    parse_report(&ran.stdout)
}

#[test]
fn absent_keys_use_contract_defaults() {
    for contents in [None, Some("# comment\n")] {
        let home = TempDir::new().expect("home");
        if let Some(text) = contents {
            write_config(home.path(), text);
        }
        let report = assert_success(&run(home.path(), &[]));
        assert_paths(home.path(), &report);
        assert_contract_defaults(&parse_doc(&report.document));
        assert!(report.source.contains("not found"), "{}", report.source);
        for location in known_databases(home.path()) {
            let text = location.display().to_string();
            assert!(
                report.source.contains(&text),
                "missing {text}\n{}",
                report.source
            );
        }
        if contents.is_none() {
            assert!(
                !app_dir_in(home.path()).exists(),
                "config must not create the app dir"
            );
        }
    }
}

#[test]
fn file_values_merge_over_defaults_and_limits_clamp() {
    let home = TempDir::new().expect("home");
    let text = "\
[index]
stale_after_minutes = 3

[scope]
mode = \"allowlist\"
exclude_chats = [\"🎉\", \"José\", \"zoe\"]
allow_chats = [\"Ada\"]

[limits]
max_messages_per_call = 1
max_chars_per_call = 40001

[audit]
enabled = false
";
    let path = write_config(home.path(), text);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("chmod");
    let report = assert_success(&run(home.path(), &[]));
    assert_eq!(fs::read_to_string(&path).expect("reread"), text);
    assert_eq!(mode_bits(&path), 0o640);
    assert!(
        !report.document.contains("40001"),
        "effective config kept the uncapped value\n{}",
        report.document
    );
    assert_paths(home.path(), &report);
    let doc = parse_doc(&report.document);
    assert!(configured_source(&doc).is_none(), "{doc:?}");
    assert_eq!(integer(&doc, "index", "stale_after_minutes"), 3);
    assert_eq!(integer(&doc, "index", "reply_window_days"), 14);
    assert_eq!(string_at(&doc, "scope", "mode"), "allowlist");
    assert_eq!(
        string_list(&doc, "scope", "exclude_chats").as_slice(),
        ["🎉", "José", "zoe"].map(str::to_string).as_slice()
    );
    assert!(string_list(&doc, "scope", "exclude_contacts").is_empty());
    assert_eq!(
        string_list(&doc, "scope", "allow_chats").as_slice(),
        ["Ada"].map(str::to_string).as_slice()
    );
    assert_eq!(integer(&doc, "limits", "max_messages_per_call"), 1);
    assert_eq!(
        integer(&doc, "limits", "max_chars_per_call"),
        CHARS_CAP as i64
    );
    assert_eq!(integer(&doc, "stats", "starter_gap_hours"), 6);
    assert!(!flag(&doc, "audit", "enabled"));
    assert!(!flag(&doc, "audit", "hash_queries"));
}

#[test]
fn zero_limits_name_the_key_and_leave_the_file() {
    for key in ["max_messages_per_call", "max_chars_per_call"] {
        let home = TempDir::new().expect("home");
        let text = format!("[limits]\n{key} = 0\n");
        let path = write_config(home.path(), &text);
        let ran = run(home.path(), &[]);
        assert_eq!(ran.code, 1, "{}", ran.stdout);
        assert!(ran.stdout.is_empty(), "{}", ran.stdout);
        assert!(ran.stderr.contains(key), "{}", ran.stderr);
        assert!(ran.stderr.contains("at least 1"), "{}", ran.stderr);
        assert_eq!(fs::read_to_string(&path).expect("reread"), text);
    }
}

#[test]
fn unknown_key_is_named_and_the_file_stays() {
    let home = TempDir::new().expect("home");
    let text = "[scope]\nnot_a_scope_key = \"x\"\n";
    let path = write_config(home.path(), text);
    let ran = run(home.path(), &[]);
    assert_eq!(ran.code, 1, "{}", ran.stdout);
    assert!(ran.stdout.is_empty(), "{}", ran.stdout);
    assert!(ran.stderr.contains("not_a_scope_key"), "{}", ran.stderr);
    assert_eq!(fs::read_to_string(&path).expect("reread"), text);
}

#[test]
fn path_flag_prints_only_the_config_path() {
    let home = TempDir::new().expect("home");
    let expected = format!("{}\n", config_file(home.path()).display());

    let missing = run(home.path(), &["--path"]);
    assert_eq!(missing.code, 0, "{}", missing.stderr);
    assert!(missing.stderr.is_empty(), "{}", missing.stderr);
    assert_eq!(missing.stdout, expected);
    assert!(!app_dir_in(home.path()).exists());

    let path = write_config(home.path(), "[limits]\nnope = 1\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("chmod");
    let before = fs::read(&path).expect("read");
    let invalid = run(home.path(), &["--path"]);
    assert_eq!(invalid.code, 0, "{}", invalid.stderr);
    assert!(invalid.stderr.is_empty(), "{}", invalid.stderr);
    assert_eq!(invalid.stdout, expected);
    assert_eq!(fs::read(&path).expect("reread"), before);
    assert_eq!(mode_bits(&path), 0o640);
}

#[test]
fn detected_source_is_the_earliest_known_database() {
    for present_from in 0..3 {
        let home = TempDir::new().expect("home");
        let locations = known_databases(home.path());
        for location in &locations[present_from..] {
            touch(location);
        }
        let report = assert_success(&run(home.path(), &[]));
        assert_eq!(
            report.source,
            locations[present_from].display().to_string(),
            "{}",
            report.source
        );
    }
}

#[test]
fn source_path_overrides_known_locations() {
    let home = TempDir::new().expect("home");
    touch(&known_databases(home.path())[0]);
    let override_path = home.path().join("custom").join("ChatStorage.sqlite");
    touch(&override_path);
    let path = override_path.to_str().expect("utf-8 path");
    write_config(home.path(), &format!("[source]\npath = \"{path}\"\n"));
    let report = assert_success(&run(home.path(), &[]));
    assert_eq!(report.source, path);
    assert_eq!(
        configured_source(&parse_doc(&report.document)).as_deref(),
        Some(path)
    );
}

#[test]
fn missing_source_path_does_not_fall_back() {
    let home = TempDir::new().expect("home");
    let known = known_databases(home.path())[0].clone();
    touch(&known);
    let missing = home.path().join("missing-ChatStorage.sqlite");
    let path = missing.to_str().expect("utf-8 path");
    write_config(home.path(), &format!("[source]\npath = \"{path}\"\n"));
    let report = assert_success(&run(home.path(), &[]));
    assert!(report.source.contains("not a file"), "{}", report.source);
    assert!(report.source.contains(path), "{}", report.source);
    assert!(
        !report.source.contains(&known.display().to_string()),
        "{}",
        report.source
    );
    assert_eq!(
        configured_source(&parse_doc(&report.document)).as_deref(),
        Some(path)
    );
}

#[test]
fn missing_home_is_an_error() {
    let mut unset = command(&[]);
    unset.env_remove("HOME");
    let unset = finish(unset);
    assert_eq!(unset.code, 1, "{}", unset.stdout);
    assert!(unset.stdout.is_empty(), "{}", unset.stdout);
    assert!(unset.stderr.contains("HOME is not set"), "{}", unset.stderr);

    let mut empty = command(&["--path"]);
    empty.env("HOME", "");
    let empty = finish(empty);
    assert_eq!(empty.code, 1, "{}", empty.stdout);
    assert!(empty.stdout.is_empty(), "{}", empty.stdout);
    assert!(empty.stderr.contains("HOME is empty"), "{}", empty.stderr);
}

fn chat_name() -> impl Strategy<Value = String> {
    proptest::string::string_regex("[a-z][a-z0-9]{0,7}").expect("name regex")
}

fn capped_limit(cap: u64) -> impl Strategy<Value = u64> {
    prop_oneof![1u64..=cap, (cap + 1)..=1_000_000_000]
}

prop_compose! {
    fn samples()(
        stale_after_minutes in prop::option::of(0u32..=1_000_000u32),
        reply_window_days in prop::option::of(0u32..=1_000_000u32),
        mode in prop::option::of(prop::sample::select(vec!["all".to_string(), "allowlist".to_string()])),
        exclude_chats in prop::option::of(prop::collection::vec(chat_name(), 0..5)),
        exclude_contacts in prop::option::of(prop::collection::vec(chat_name(), 0..5)),
        allow_chats in prop::option::of(prop::collection::vec(chat_name(), 0..5)),
        max_messages_per_call in prop::option::of(capped_limit(MESSAGES_CAP)),
        max_chars_per_call in prop::option::of(capped_limit(CHARS_CAP)),
        starter_gap_hours in prop::option::of(0u32..=1_000_000u32),
        audit_enabled in prop::option::of(any::<bool>()),
        hash_queries in prop::option::of(any::<bool>()),
        override_source in any::<bool>(),
    ) -> Sample {
        Sample {
            stale_after_minutes,
            reply_window_days,
            mode,
            exclude_chats,
            exclude_contacts,
            allow_chats,
            max_messages_per_call,
            max_chars_per_call,
            starter_gap_hours,
            audit_enabled,
            hash_queries,
            override_source,
        }
    }
}

/// Contract defaults and caps, computed here and not by `Config::from_toml`.
fn expected_effective(sample: &Sample, source_path: Option<&str>) -> Effective {
    Effective {
        source_path: source_path.map(str::to_string),
        stale_after_minutes: i64::from(sample.stale_after_minutes.unwrap_or(10)),
        reply_window_days: i64::from(sample.reply_window_days.unwrap_or(14)),
        mode: sample.mode.clone().unwrap_or_else(|| "all".to_string()),
        exclude_chats: sample.exclude_chats.clone().unwrap_or_default(),
        exclude_contacts: sample.exclude_contacts.clone().unwrap_or_default(),
        allow_chats: sample.allow_chats.clone().unwrap_or_default(),
        max_messages_per_call: capped(sample.max_messages_per_call, MESSAGES_CAP),
        max_chars_per_call: capped(sample.max_chars_per_call, CHARS_CAP),
        starter_gap_hours: i64::from(sample.starter_gap_hours.unwrap_or(6)),
        audit_enabled: sample.audit_enabled.unwrap_or(true),
        hash_queries: sample.hash_queries.unwrap_or(false),
    }
}

fn capped(value: Option<u64>, cap: u64) -> i64 {
    match value {
        None => cap as i64,
        Some(value) if value > cap => cap as i64,
        Some(value) => value as i64,
    }
}

fn render(sample: &Sample, source: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(path) = source {
        out.push_str("[source]\n");
        out.push_str(&format!("path = \"{path}\"\n"));
    }
    if sample.stale_after_minutes.is_some() || sample.reply_window_days.is_some() {
        out.push_str("[index]\n");
        if let Some(value) = sample.stale_after_minutes {
            out.push_str(&format!("stale_after_minutes = {value}\n"));
        }
        if let Some(value) = sample.reply_window_days {
            out.push_str(&format!("reply_window_days = {value}\n"));
        }
    }
    if sample.mode.is_some()
        || sample.exclude_chats.is_some()
        || sample.exclude_contacts.is_some()
        || sample.allow_chats.is_some()
    {
        out.push_str("[scope]\n");
        if let Some(mode) = &sample.mode {
            out.push_str(&format!("mode = \"{mode}\"\n"));
        }
        if let Some(values) = &sample.exclude_chats {
            push_list(&mut out, "exclude_chats", values);
        }
        if let Some(values) = &sample.exclude_contacts {
            push_list(&mut out, "exclude_contacts", values);
        }
        if let Some(values) = &sample.allow_chats {
            push_list(&mut out, "allow_chats", values);
        }
    }
    if sample.max_messages_per_call.is_some() || sample.max_chars_per_call.is_some() {
        out.push_str("[limits]\n");
        if let Some(value) = sample.max_messages_per_call {
            out.push_str(&format!("max_messages_per_call = {value}\n"));
        }
        if let Some(value) = sample.max_chars_per_call {
            out.push_str(&format!("max_chars_per_call = {value}\n"));
        }
    }
    if let Some(value) = sample.starter_gap_hours {
        out.push_str("[stats]\n");
        out.push_str(&format!("starter_gap_hours = {value}\n"));
    }
    if sample.audit_enabled.is_some() || sample.hash_queries.is_some() {
        out.push_str("[audit]\n");
        if let Some(value) = sample.audit_enabled {
            out.push_str(&format!("enabled = {value}\n"));
        }
        if let Some(value) = sample.hash_queries {
            out.push_str(&format!("hash_queries = {value}\n"));
        }
    }
    out
}

fn push_list(out: &mut String, key: &str, values: &[String]) {
    out.push_str(key);
    out.push_str(" = [");
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('"');
        out.push_str(value);
        out.push('"');
    }
    out.push_str("]\n");
}

fn read_effective(doc: &toml::Table) -> Effective {
    Effective {
        source_path: configured_source(doc),
        stale_after_minutes: integer(doc, "index", "stale_after_minutes"),
        reply_window_days: integer(doc, "index", "reply_window_days"),
        mode: string_at(doc, "scope", "mode"),
        exclude_chats: string_list(doc, "scope", "exclude_chats"),
        exclude_contacts: string_list(doc, "scope", "exclude_contacts"),
        allow_chats: string_list(doc, "scope", "allow_chats"),
        max_messages_per_call: integer(doc, "limits", "max_messages_per_call"),
        max_chars_per_call: integer(doc, "limits", "max_chars_per_call"),
        starter_gap_hours: integer(doc, "stats", "starter_gap_hours"),
        audit_enabled: flag(doc, "audit", "enabled"),
        hash_queries: flag(doc, "audit", "hash_queries"),
    }
}

fn proptest_config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(proptest_config())]

    #[test]
    fn effective_config_merges_defaults_and_clamps_limits(sample in samples()) {
        let home = TempDir::new().expect("home");
        let source = sample.override_source.then(|| {
            let path = home.path().join("source-override.sqlite");
            touch(&path);
            path
        });
        let source_text = source.as_ref().map(|path| path.to_str().expect("utf-8 path"));
        let document = render(&sample, source_text);
        write_config(home.path(), &document);
        let ran = run(home.path(), &[]);
        prop_assert_eq!(ran.code, 0, "sample {:?}\n{}{}", sample, ran.stdout, ran.stderr);
        prop_assert!(ran.stderr.is_empty(), "{}", ran.stderr);
        let report = parse_report(&ran.stdout);
        let dir = app_dir_in(home.path());
        prop_assert_eq!(&report.app_dir, &dir.display().to_string());
        prop_assert_eq!(
            &report.config,
            &dir.join("config.toml").display().to_string()
        );
        prop_assert_eq!(&report.index, &dir.join("index.db").display().to_string());
        prop_assert_eq!(
            &report.audit_log,
            &dir.join("audit.jsonl").display().to_string()
        );
        let got = read_effective(&parse_doc(&report.document));
        let want = expected_effective(&sample, source_text);
        prop_assert_eq!(&got, &want, "sample {:?}\n{}", sample, report.document);
        if let Some(path) = source_text {
            prop_assert_eq!(&report.source, &path.to_string());
        } else {
            prop_assert!(
                report.source.contains("not found"),
                "sample {:?}\n{}",
                sample,
                report.source
            );
        }
        prop_assert_eq!(
            fs::read_to_string(config_file(home.path())).expect("reread"),
            document
        );
    }
}
