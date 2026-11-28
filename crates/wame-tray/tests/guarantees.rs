//! Principle II source guarantees for the tray (FR-031, FR-020, FR-032).
//!
//! The oracle is the banned-token list and the `main.rs` call rule in this
//! file. It reads `crates/wame-tray/src` as text and does not call the tray.
//!
//! data-model.md bans `rename`; tasks.md bans `fs::rename`. `rename` is the
//! higher-precedence wording and still matches `fs::rename`. tasks.md also
//! bans `std::net`, which data-model.md covers through the dependency closure
//! rather than a source scan. Both bans are enforced here.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const FORBIDDEN: &[&str] = &[
    "fs::write",
    "File::create",
    "OpenOptions",
    "create_dir",
    "rename",
    "std::net",
];

const TRAY_CONFIG_CALLS: &[&str] = &[
    "set_activation_policy",
    "with_icon_templated",
    "with_autosave_name",
];

const WINDOW_TOKENS: &[&str] = &["WindowBuilder", "Window::new"];

const KNOWN_SOURCES: &[&str] = &[
    "icon.rs",
    "lib.rs",
    "locate.rs",
    "main.rs",
    "model.rs",
    "parse.rs",
    "runner.rs",
];

const PASSING_BINDING: &str = r#"
fn tao_activation_policy(policy: model::ActivationPolicy) -> TaoActivationPolicy {
    match policy {
        model::ActivationPolicy::Accessory => TaoActivationPolicy::Accessory,
    }
}
fn main() {
    let config = model::TrayConfig::default();
    event_loop.set_activation_policy(tao_activation_policy(config.activation_policy));
    builder.with_icon_templated(menu_bar_icon(&config));
    builder.with_autosave_name(config.autosave_name);
}
"#;

const PASSING_FIELD: &str = r#"
struct App {
    config: model::TrayConfig,
}
fn install() {
    set_activation_policy(tao_activation_policy(self.config.activation_policy));
    with_icon_templated(menu_bar_icon(&self.config));
    with_autosave_name(self.config.autosave_name);
}
"#;

const PASSING_DIRECT: &str = r#"
fn main() {
    set_activation_policy(TrayConfig::default().activation_policy);
    with_icon_templated(TrayConfig::default().icon_templated);
    with_autosave_name(TrayConfig::default().autosave_name);
}
"#;

const PASSING_NOT_A_WINDOW: &str = r#"
fn WindowBuilderish() {}
fn main() {
    let config = TrayConfig::default();
    set_activation_policy(config.activation_policy);
    with_icon_templated(config.icon_templated);
    with_autosave_name(config.autosave_name);
    let _later = Window::newer();
}
"#;

const FAILING_UNRELATED_CONFIG: &str = r#"
fn main() {
    let config = 1;
    set_activation_policy(config);
    with_icon_templated(config);
    with_autosave_name(config);
}
"#;

const FAILING_COMMENT_ONLY: &str = r#"
fn main() {
    let config = TrayConfig::default();
    // set_activation_policy(config.activation_policy);
    with_icon_templated(config.icon_templated);
    with_autosave_name(config.autosave_name);
}
"#;

const FAILING_ACCESSORY_LITERAL: &str = r#"
fn main() {
    let config = TrayConfig::default();
    set_activation_policy(TaoActivationPolicy::Accessory);
    with_icon_templated(config.icon_templated);
    with_autosave_name(config.autosave_name);
}
"#;

const FAILING_STRING_LITERAL: &str = r#"
fn main() {
    let config = TrayConfig::default();
    set_activation_policy(config.activation_policy);
    with_icon_templated(config.icon_templated);
    with_autosave_name("config");
}
"#;

const FAILING_WINDOW: &str = r#"
fn main() {
    let config = TrayConfig::default();
    set_activation_policy(config.activation_policy);
    with_icon_templated(config.icon_templated);
    with_autosave_name(config.autosave_name);
    let _built = WindowBuilder::new();
    let _opened = Window::new();
}
"#;

#[test]
fn tray_sources_do_not_write_files_or_name_std_net() {
    let files = read_sources();
    for name in KNOWN_SOURCES {
        assert!(
            files.contains_key(*name),
            "missing crates/wame-tray/src/{name}"
        );
    }
    let mut hits = Vec::new();
    for (path, source) in &files {
        hits.extend(forbidden_hits(path, source));
    }
    assert!(
        hits.is_empty(),
        "forbidden tokens in crates/wame-tray/src:\n{}",
        hits.join("\n")
    );
}

#[test]
fn main_takes_policy_icon_and_autosave_from_tray_config_and_opens_no_window() {
    let main = tray_main();
    assert!(
        main.contains("fn main"),
        "main.rs is not the tray entry point"
    );
    if let Err(error) = check_main(&main) {
        panic!("{error}");
    }
}

#[test]
fn inserting_a_forbidden_token_into_real_source_is_reported() {
    let main = tray_main();
    let mut missed = Vec::new();
    for token in FORBIDDEN {
        let mutated = format!("{main}\nfn cheat() {{ let _ = {token}; }}\n");
        let hits = forbidden_hits("main.rs", &mutated);
        if !hits.iter().any(|hit| hit.contains(token)) {
            missed.push((*token).to_string());
        }
    }
    assert!(
        missed.is_empty(),
        "scanner missed inserted tokens: {}",
        missed.join(", ")
    );
}

#[test]
fn dropping_a_tray_config_call_is_rejected() {
    let main = tray_main();
    if let Err(error) = check_main(&main) {
        panic!("unmodified main.rs: {error}");
    }
    for name in TRAY_CONFIG_CALLS {
        let dropped = main.replace(name, &format!("{name}_removed"));
        let error = match check_main(&dropped) {
            Ok(()) => panic!("removing {name} was accepted"),
            Err(error) => error,
        };
        assert!(error.contains("does not call"), "{error}");
        assert!(error.contains(name), "{error}");
    }
}

#[test]
fn replacing_a_tray_config_argument_with_a_literal_is_rejected() {
    let main = tray_main();
    let sites = calls_in(&main).unwrap_or_else(|error| panic!("{error}"));
    let replacements = [
        (
            "set_activation_policy",
            "TaoActivationPolicy::Accessory",
            "does not reference",
        ),
        ("with_icon_templated", "true", "literal"),
        ("with_autosave_name", "\"dev.wame.tray\"", "literal"),
    ];
    for (name, replacement, needle) in replacements {
        let site = sites
            .get(name)
            .and_then(|found| found.first())
            .unwrap_or_else(|| panic!("main.rs has no {name} call"));
        let mutated = splice(&main, site.arg_start, site.arg_end, replacement);
        let error = match check_main(&mutated) {
            Ok(()) => panic!("{name} accepted argument {replacement}"),
            Err(error) => error,
        };
        assert!(error.contains(name), "{error}");
        assert!(
            error.contains(needle),
            "{name}: error {error:?} does not mention {needle}"
        );
    }
}

#[test]
fn appending_a_window_to_main_is_rejected() {
    let main = tray_main();
    let mutated =
        format!("{main}\nfn cheat() {{ let _ = WindowBuilder::new(); let _ = Window::new(); }}\n");
    let error = match check_main(&mutated) {
        Ok(()) => panic!("a window constructor was accepted"),
        Err(error) => error,
    };
    assert!(error.contains("WindowBuilder"), "{error}");
    assert!(error.contains("Window::new"), "{error}");
}

#[test]
fn a_config_binding_counts_when_the_call_does_not_name_tray_config() {
    assert!(
        PASSING_BINDING.contains("TaoActivationPolicy::Accessory"),
        "the mapper fixture should keep the Accessory literal"
    );
    let sites = calls_in(PASSING_BINDING).unwrap_or_else(|error| panic!("{error}"));
    for name in TRAY_CONFIG_CALLS {
        let site = sites
            .get(*name)
            .and_then(|found| found.first())
            .unwrap_or_else(|| panic!("{name} missing from the binding fixture"));
        let arg = arg_text(PASSING_BINDING, site);
        assert!(
            !arg.contains("TrayConfig"),
            "{name} argument {arg} names the type; this fixture must use the config binding"
        );
    }
    if let Err(error) = check_main(PASSING_BINDING) {
        panic!("{error}");
    }
}

#[test]
fn field_bindings_and_direct_tray_config_expressions_are_accepted() {
    for source in [PASSING_FIELD, PASSING_DIRECT, PASSING_NOT_A_WINDOW] {
        if let Err(error) = check_main(source) {
            panic!("{source}\n{error}");
        }
    }
}

#[test]
fn literals_comments_unrelated_bindings_and_windows_are_rejected() {
    let cases = [
        (FAILING_UNRELATED_CONFIG, "does not reference"),
        (FAILING_COMMENT_ONLY, "does not call"),
        (FAILING_ACCESSORY_LITERAL, "does not reference"),
        (FAILING_STRING_LITERAL, "literal"),
        (FAILING_WINDOW, "WindowBuilder"),
        (FAILING_WINDOW, "Window::new"),
    ];
    for (source, needle) in cases {
        let error = match check_main(source) {
            Ok(()) => panic!("expected failure mentioning {needle}\n{source}"),
            Err(error) => error,
        };
        assert!(
            error.contains(needle),
            "error {error:?} does not mention {needle}"
        );
    }
}

#[test]
fn prefixed_write_and_network_forms_count_and_letter_overlap_does_not() {
    let caught = [
        ("std::fs::rename(a, b)", "rename"),
        ("std::fs::create_dir_all(p)", "create_dir"),
        ("std::fs::File::create_new(p)", "File::create"),
        ("std::fs::write(p, bytes)", "fs::write"),
        ("std::fs::OpenOptions::new()", "OpenOptions"),
        ("use std::net::TcpStream;", "std::net"),
        ("// fs::write is still an occurrence", "fs::write"),
    ];
    for (source, token) in caught {
        let hits = forbidden_hits("snippet.rs", source);
        assert!(
            hits.iter().any(|hit| hit.contains(token)),
            "{source} should report {token}, hits={hits:?}"
        );
    }
    let allowed = "fn prerename(not_create_dir: u8) { let filesystem_write = not_create_dir; }\n";
    let hits = forbidden_hits("snippet.rs", allowed);
    assert!(hits.is_empty(), "overlap was banned: {hits:?}");
}

fn read_sources() -> BTreeMap<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = BTreeMap::new();
    walk(&root, &root, &mut files);
    assert!(
        !files.is_empty(),
        "crates/wame-tray/src contains no Rust files"
    );
    files
}

fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk(root, &path, files);
            continue;
        }
        if path.extension().is_some_and(|ext| ext == "rs") {
            let key = path
                .strip_prefix(root)
                .unwrap_or_else(|err| panic!("strip {}: {err}", path.display()));
            let key = key
                .to_str()
                .unwrap_or_else(|| panic!("non-utf8 path {}", path.display()))
                .to_string();
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            files.insert(key, text);
        }
    }
}

fn tray_main() -> String {
    read_sources()
        .remove("main.rs")
        .expect("crates/wame-tray/src/main.rs")
}

fn forbidden_hits(path: &str, source: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for token in FORBIDDEN {
        if let Some(line) = first_line(source, token, false) {
            hits.push(format!("{path}:{line}: {token}"));
        }
    }
    hits
}

fn first_line(source: &str, token: &str, right_boundary: bool) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut from = 0;
    while from < source.len() {
        let rel = source[from..].find(token)?;
        let abs = from + rel;
        let left_ok = abs == 0 || !is_ident_byte(bytes[abs - 1]);
        let after = abs + token.len();
        let right_ok = !right_boundary || after >= bytes.len() || !is_ident_byte(bytes[after]);
        if left_ok && right_ok {
            let line = source[..abs].bytes().filter(|byte| *byte == b'\n').count() + 1;
            return Some(line);
        }
        from = abs + 1;
    }
    None
}

fn contains_exact(source: &str, token: &str) -> bool {
    first_line(source, token, true).is_some()
}

fn check_main(source: &str) -> Result<(), String> {
    let mut errors = Vec::new();
    for token in WINDOW_TOKENS {
        if contains_exact(source, token) {
            errors.push(format!("main.rs contains {token}"));
        }
    }
    let toks = tokenize(source);
    let bindings = tray_config_bindings(source, &toks);
    let calls = calls_in_toks(source, &toks)?;
    for name in TRAY_CONFIG_CALLS {
        let Some(sites) = calls.get(*name).filter(|sites| !sites.is_empty()) else {
            errors.push(format!("main.rs does not call {name}"));
            continue;
        };
        for site in sites {
            let arg = arg_text(source, site);
            if is_literal(arg, &site.idents) {
                errors.push(format!("{name} argument is a literal: {arg}"));
            } else if !references_tray_config(&site.idents, &bindings) {
                errors.push(format!(
                    "{name} argument does not reference TrayConfig or a binding taken from it (bindings {bindings:?}): {arg}"
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn references_tray_config(idents: &[String], bindings: &BTreeSet<String>) -> bool {
    idents
        .iter()
        .any(|ident| ident == "TrayConfig" || bindings.contains(ident))
}

fn is_literal(arg: &str, idents: &[String]) -> bool {
    let trimmed = arg.trim();
    if trimmed == "true" || trimmed == "false" {
        return true;
    }
    if !idents.is_empty() {
        return false;
    }
    is_quoted(trimmed) || is_number(trimmed)
}

fn is_quoted(arg: &str) -> bool {
    let Some(first) = arg.as_bytes().first() else {
        return false;
    };
    match first {
        b'"' | b'\'' => true,
        b'b' | b'c' | b'r' => arg.contains('"') || arg.contains('\''),
        _ => false,
    }
}

fn is_number(arg: &str) -> bool {
    let rest = arg.strip_prefix('-').unwrap_or(arg);
    let mut body_end = 0;
    let mut saw_digit = false;
    for (index, ch) in rest.char_indices() {
        if ch.is_ascii_digit() {
            saw_digit = true;
            body_end = index + 1;
            continue;
        }
        if ch == '_' || ch == '.' {
            body_end = index + 1;
            continue;
        }
        break;
    }
    if !saw_digit {
        return false;
    }
    let suffix = &rest[body_end..];
    suffix.is_empty()
        || matches!(
            suffix,
            "u8" | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
        )
}

struct CallSite {
    arg_start: usize,
    arg_end: usize,
    idents: Vec<String>,
}

fn arg_text<'a>(source: &'a str, site: &CallSite) -> &'a str {
    source[site.arg_start..site.arg_end].trim()
}

fn calls_in_toks(source: &str, toks: &[Tok]) -> Result<BTreeMap<String, Vec<CallSite>>, String> {
    let mut found: BTreeMap<String, Vec<CallSite>> = BTreeMap::new();
    let mut index = 0;
    while index < toks.len() {
        if toks[index].kind != Kind::Ident {
            index += 1;
            continue;
        }
        let name = text(source, &toks[index]);
        if !TRAY_CONFIG_CALLS.contains(&name) || kind_at(toks, index + 1) != Some(Kind::LParen) {
            index += 1;
            continue;
        }
        let close = matching_paren(toks, index + 1)
            .ok_or_else(|| format!("{name} call has unbalanced parentheses"))?;
        let mut idents = Vec::new();
        for tok in &toks[index + 2..close] {
            if tok.kind == Kind::Ident {
                idents.push(text(source, tok).to_string());
            }
        }
        found.entry(name.to_string()).or_default().push(CallSite {
            arg_start: toks[index + 1].end,
            arg_end: toks[close].start,
            idents,
        });
        index = close + 1;
    }
    Ok(found)
}

fn matching_paren(toks: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (index, tok) in toks.iter().enumerate().skip(open) {
        match tok.kind {
            Kind::LParen => depth += 1,
            Kind::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn tray_config_bindings(source: &str, toks: &[Tok]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for index in 0..toks.len() {
        if toks[index].kind != Kind::Ident {
            continue;
        }
        if let Some(name) = let_binding(source, toks, index) {
            names.insert(name);
        }
        if let Some(name) = typed_binding(source, toks, index) {
            names.insert(name);
        }
    }
    names
}

fn let_binding(source: &str, toks: &[Tok], index: usize) -> Option<String> {
    let keyword = text(source, &toks[index]);
    if !matches!(keyword, "let" | "const" | "static") {
        return None;
    }
    let mut cursor = index + 1;
    if matches!(keyword, "let" | "static") && ident_is(source, toks, cursor, "mut") {
        cursor += 1;
    }
    let name = ident_at(source, toks, cursor)?;
    if is_noise_name(name) {
        return None;
    }
    cursor += 1;
    if kind_at(toks, cursor) == Some(Kind::Colon) && !is_path_sep(toks, cursor) {
        let (seen, next) = scan_region(source, toks, cursor + 1, Stop::Type);
        if seen {
            return Some(name.to_string());
        }
        cursor = next;
    }
    if kind_at(toks, cursor) == Some(Kind::Eq) {
        let (seen, _) = scan_region(source, toks, cursor + 1, Stop::Value);
        if seen {
            return Some(name.to_string());
        }
    }
    None
}

fn typed_binding(source: &str, toks: &[Tok], index: usize) -> Option<String> {
    if kind_at(toks, index + 1) != Some(Kind::Colon) || is_path_sep(toks, index + 1) {
        return None;
    }
    let name = text(source, &toks[index]);
    if is_noise_name(name) {
        return None;
    }
    let (seen, _) = scan_region(source, toks, index + 2, Stop::Type);
    if seen { Some(name.to_string()) } else { None }
}

fn is_noise_name(name: &str) -> bool {
    matches!(
        name,
        "let"
            | "mut"
            | "fn"
            | "struct"
            | "enum"
            | "impl"
            | "use"
            | "pub"
            | "mod"
            | "const"
            | "static"
            | "type"
            | "where"
            | "match"
            | "if"
            | "else"
            | "return"
            | "for"
            | "while"
            | "loop"
            | "as"
            | "in"
            | "ref"
            | "self"
            | "Self"
            | "crate"
            | "super"
            | "async"
            | "await"
            | "move"
            | "dyn"
            | "true"
            | "false"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Type,
    Value,
}

fn scan_region(source: &str, toks: &[Tok], start: usize, stop: Stop) -> (bool, usize) {
    let mut depth = 0i32;
    let mut seen = false;
    let mut index = start;
    while index < toks.len() {
        let kind = toks[index].kind;
        match kind {
            Kind::LParen | Kind::LBrace => depth += 1,
            Kind::RParen | Kind::RBrace => {
                if depth == 0 {
                    return (seen, index);
                }
                depth -= 1;
            }
            Kind::Comma | Kind::Semi | Kind::Eq if depth == 0 && stops(stop, kind) => {
                return (seen, index);
            }
            Kind::Ident if text(source, &toks[index]) == "TrayConfig" => seen = true,
            _ => {}
        }
        index += 1;
    }
    (seen, index)
}

fn stops(stop: Stop, kind: Kind) -> bool {
    match stop {
        Stop::Type => matches!(kind, Kind::Comma | Kind::Semi | Kind::Eq),
        Stop::Value => kind == Kind::Semi,
    }
}

fn ident_at<'a>(source: &'a str, toks: &'a [Tok], index: usize) -> Option<&'a str> {
    let tok = toks.get(index)?;
    if tok.kind == Kind::Ident {
        Some(text(source, tok))
    } else {
        None
    }
}

fn ident_is(source: &str, toks: &[Tok], index: usize, name: &str) -> bool {
    ident_at(source, toks, index) == Some(name)
}

fn kind_at(toks: &[Tok], index: usize) -> Option<Kind> {
    toks.get(index).map(|tok| tok.kind)
}

fn is_path_sep(toks: &[Tok], colon: usize) -> bool {
    kind_at(toks, colon) == Some(Kind::Colon) && kind_at(toks, colon + 1) == Some(Kind::Colon)
}

fn splice(source: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut out = String::with_capacity(source.len() + replacement.len());
    out.push_str(&source[..start]);
    out.push_str(replacement);
    out.push_str(&source[end..]);
    out
}

struct Tok {
    kind: Kind,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ident,
    Colon,
    Eq,
    Semi,
    Comma,
    LParen,
    RParen,
    LBrace,
    RBrace,
}

fn text<'a>(source: &'a str, tok: &Tok) -> &'a str {
    &source[tok.start..tok.end]
}

fn tokenize(source: &str) -> Vec<Tok> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut out = Vec::new();
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if bytes[index] >= 128 {
            let ch = source[index..].chars().next().expect("utf-8 scalar");
            index += ch.len_utf8();
            continue;
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'/') {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index = skip_block(bytes, index);
            continue;
        }
        if is_ident_start(bytes[index]) {
            index = push_word(source, bytes, index, &mut out);
            continue;
        }
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        if bytes[index] == b'\'' {
            index = if is_char_literal(source, index) {
                skip_char_literal(source, index)
            } else {
                skip_lifetime(bytes, index)
            };
            continue;
        }
        if let Some(kind) = punct(bytes[index]) {
            out.push(Tok {
                kind,
                start: index,
                end: index + 1,
            });
        }
        index += 1;
    }
    out
}

fn push_word(source: &str, bytes: &[u8], start: usize, out: &mut Vec<Tok>) -> usize {
    let mut index = start + 1;
    while index < bytes.len() && is_ident_continue(bytes[index]) {
        index += 1;
    }
    let word = &source[start..index];
    if matches!(word, "r" | "br" | "cr") && starts_raw_string(bytes, index) {
        return skip_raw_string(bytes, index);
    }
    if matches!(word, "b" | "c") && bytes.get(index) == Some(&b'"') {
        return skip_string(bytes, index);
    }
    if word == "b" && bytes.get(index) == Some(&b'\'') {
        return skip_char_literal(source, index);
    }
    if word == "r" && bytes.get(index) == Some(&b'#') {
        index += 1;
        if index < bytes.len() && is_ident_start(bytes[index]) {
            let ident_start = index;
            index += 1;
            while index < bytes.len() && is_ident_continue(bytes[index]) {
                index += 1;
            }
            out.push(Tok {
                kind: Kind::Ident,
                start: ident_start,
                end: index,
            });
        }
        return index;
    }
    out.push(Tok {
        kind: Kind::Ident,
        start,
        end: index,
    });
    index
}

fn starts_raw_string(bytes: &[u8], mut index: usize) -> bool {
    if index >= bytes.len() {
        return false;
    }
    if bytes[index] == b'"' {
        return true;
    }
    while index < bytes.len() && bytes[index] == b'#' {
        index += 1;
    }
    index < bytes.len() && bytes[index] == b'"'
}

fn skip_raw_string(bytes: &[u8], mut index: usize) -> usize {
    let mut hashes = 0usize;
    while index < bytes.len() && bytes[index] == b'#' {
        hashes += 1;
        index += 1;
    }
    if index < bytes.len() && bytes[index] == b'"' {
        index += 1;
    }
    while index < bytes.len() {
        if bytes[index] == b'"' && has_hashes(bytes, index + 1, hashes) {
            return index + 1 + hashes;
        }
        index += 1;
    }
    bytes.len()
}

fn has_hashes(bytes: &[u8], start: usize, hashes: usize) -> bool {
    if start + hashes > bytes.len() {
        return false;
    }
    bytes[start..start + hashes]
        .iter()
        .all(|byte| *byte == b'#')
}

fn skip_string(bytes: &[u8], mut index: usize) -> usize {
    index += 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = skip_escape(bytes, index);
            continue;
        }
        if bytes[index] == b'"' {
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_escape(bytes: &[u8], mut index: usize) -> usize {
    index += 1;
    if index < bytes.len() && bytes[index] == b'u' {
        index += 1;
        if index < bytes.len() && bytes[index] == b'{' {
            while index < bytes.len() && bytes[index] != b'}' {
                index += 1;
            }
            if index < bytes.len() {
                index += 1;
            }
            return index;
        }
    }
    if index < bytes.len() {
        index += 1;
    }
    index
}

fn skip_block(bytes: &[u8], mut index: usize) -> usize {
    index += 2;
    let mut depth = 1i32;
    while index + 1 < bytes.len() {
        if bytes[index] == b'/' && bytes[index + 1] == b'*' {
            depth += 1;
            index += 2;
            continue;
        }
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            depth -= 1;
            index += 2;
            if depth == 0 {
                return index;
            }
            continue;
        }
        index += 1;
    }
    bytes.len()
}

fn is_char_literal(source: &str, index: usize) -> bool {
    let bytes = source.as_bytes();
    if index + 1 >= bytes.len() {
        return false;
    }
    if bytes[index + 1] == b'\\' {
        return true;
    }
    if bytes[index + 1] < 128 {
        return index + 2 < bytes.len() && bytes[index + 2] == b'\'';
    }
    let Some(ch) = source[index + 1..].chars().next() else {
        return false;
    };
    let after = index + 1 + ch.len_utf8();
    after < bytes.len() && bytes[after] == b'\''
}

fn skip_char_literal(source: &str, index: usize) -> usize {
    let bytes = source.as_bytes();
    if index + 1 >= bytes.len() {
        return bytes.len();
    }
    let mut cursor = index + 1;
    if bytes[cursor] == b'\\' {
        cursor = skip_escape(bytes, cursor);
    } else if bytes[cursor] < 128 {
        cursor += 1;
    } else if let Some(ch) = source[cursor..].chars().next() {
        cursor += ch.len_utf8();
    }
    if cursor < bytes.len() && bytes[cursor] == b'\'' {
        cursor += 1;
    }
    cursor
}

fn skip_lifetime(bytes: &[u8], index: usize) -> usize {
    let mut cursor = index + 1;
    while cursor < bytes.len() && is_ident_continue(bytes[cursor]) {
        cursor += 1;
    }
    cursor
}

fn punct(byte: u8) -> Option<Kind> {
    Some(match byte {
        b':' => Kind::Colon,
        b'=' => Kind::Eq,
        b';' => Kind::Semi,
        b',' => Kind::Comma,
        b'(' => Kind::LParen,
        b')' => Kind::RParen,
        b'{' => Kind::LBrace,
        b'}' => Kind::RBrace,
        _ => return None,
    })
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_ident_byte(byte: u8) -> bool {
    is_ident_continue(byte)
}

fn calls_in(source: &str) -> Result<BTreeMap<String, Vec<CallSite>>, String> {
    let toks = tokenize(source);
    calls_in_toks(source, &toks)
}
