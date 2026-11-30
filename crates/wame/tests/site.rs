//! Oracles for `site/index.html`.
//!
//! Expected phrases, the seven tool names, the fixed download URL, and the
//! glyph geometry are written here from the site contract and `icon.rs`.
//! The page is only read. Nothing in this file asks the page what the
//! expected value should be.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const LATEST: &str = "https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg";

const TOOLS: [&str; 7] = [
    "list_chats",
    "get_chat_messages",
    "search_messages",
    "get_message_context",
    "list_contacts",
    "get_stats",
    "get_sync_status",
];

/// English section text required by the site contract.
const ENGLISH: [&str; 24] = [
    "For friends, family and fools",
    "What it does",
    "What you need",
    "Download",
    "Install",
    "Open Anyway",
    "Full Disk Access",
    "Things to ask Claude",
    "What stays private",
    "Remove it",
    "Technical notes",
    "How it works",
    "MCP tools",
    "Command line",
    "Configuration and scope",
    "Guarantees",
    "What the installer changes",
    "Verify a download",
    "shasum -a 256 -c SHA256SUMS",
    "pkgutil --check-signature",
    "codesign -dv --verbose=4",
    "Build from source",
    "How releases are made",
    "all releases",
];

/// Spanish counterparts. Commands and macOS control names stay as written
/// in the contract; the part titles are the contract's own Spanish.
const SPANISH: [&str; 24] = [
    "Para amigos, familia y despistados",
    "Qué hace",
    "Qué necesitas",
    "Descarga",
    "Instalación",
    "Open Anyway",
    "Full Disk Access",
    "Qué puedes preguntarle a Claude",
    "Qué queda en privado",
    "Cómo quitarlo",
    "Notas técnicas",
    "Cómo funciona",
    "Herramientas MCP",
    "Línea de comandos",
    "Configuración y alcance",
    "Garantías",
    "Qué cambia el instalador",
    "Verificar una descarga",
    "shasum -a 256 -c SHA256SUMS",
    "pkgutil --check-signature",
    "codesign -dv --verbose=4",
    "Compilar desde el código",
    "Cómo se publican las versiones",
    "todas las versiones",
];

/// Speech-bubble edges from `crates/wame-tray/src/icon.rs`.
///
/// Pixels are inclusive. The SVG rect covers those pixel squares:
/// left 4, top 2, right edge 32 (pixel 31), bottom edge 23 (pixel 22),
/// corner radius 6. The tail is the same three points.
const GLYPH_RECT: &str = "x=\"4\" y=\"2\" width=\"28\" height=\"21\" rx=\"6\"";
const GLYPH_TAIL: &str = "points=\"8,18 17,18 9,33\"";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefKind {
    Src,
    Href,
    Url,
    Import,
}

struct Reference {
    kind: RefKind,
    value: String,
}

struct Block {
    lang: String,
    id: String,
    inner: String,
}

struct OpenEl {
    name: String,
    pair: Option<String>,
    lang: Option<String>,
    body_start: usize,
}

struct Walk {
    blocks: Vec<Block>,
    refs: Vec<Reference>,
    script: String,
    script_src: bool,
    stylesheet: bool,
    unpaired_lang: Vec<String>,
    root_lang: Option<String>,
}

fn read_page() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("site")
        .join("index.html");
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn page() -> Walk {
    let html = read_page();
    walk(&html).unwrap_or_else(|err| panic!("site/index.html: {err}"))
}

fn walk(html: &str) -> Result<Walk, String> {
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut stack: Vec<OpenEl> = Vec::new();
    let mut blocks = Vec::new();
    let mut refs = Vec::new();
    let mut script = String::new();
    let mut script_src = false;
    let mut stylesheet = false;
    let mut unpaired_lang = Vec::new();
    let mut root_lang = None;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            if stack.iter().any(|el| el.name == "script") {
                script.push_str(&html[start..i]);
            }
            continue;
        }
        if html[i..].starts_with("<!--") {
            let Some(rel) = html[i + 4..].find("-->") else {
                return Err("unclosed comment".into());
            };
            i = i + 4 + rel + 3;
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            let Some(rel) = html[i..].find('>') else {
                return Err("unclosed declaration".into());
            };
            i += rel + 1;
            continue;
        }
        let tag = parse_tag(html, i)?;
        if tag.closing {
            let Some(open) = stack.pop() else {
                return Err(format!("</{}> has no open tag", tag.name));
            };
            if open.name != tag.name {
                return Err(format!("</{}> closes <{}>", tag.name, open.name));
            }
            if let Some(id) = open.pair {
                blocks.push(Block {
                    lang: open.lang.unwrap_or_default(),
                    id,
                    inner: html[open.body_start..i].to_string(),
                });
            }
        } else {
            if let Some(value) = tag.attrs.get("src") {
                refs.push(Reference {
                    kind: RefKind::Src,
                    value: value.clone(),
                });
            }
            if let Some(value) = tag.attrs.get("href") {
                refs.push(Reference {
                    kind: RefKind::Href,
                    value: value.clone(),
                });
            }
            if tag.name == "script" && tag.attrs.contains_key("src") {
                script_src = true;
            }
            if tag.name == "link" {
                let rel = tag
                    .attrs
                    .get("rel")
                    .map(|value| value.to_ascii_lowercase())
                    .unwrap_or_default();
                if rel.split_whitespace().any(|part| part == "stylesheet") {
                    stylesheet = true;
                }
            }
            let lang = tag.attrs.get("lang").cloned();
            let pair = tag.attrs.get("data-pair").cloned();
            if tag.name == "html" {
                root_lang = lang.clone();
            } else if lang.is_some() && pair.is_none() {
                unpaired_lang.push(tag.name.clone());
            }
            let pushes = !tag.self_closing && !is_void(&tag.name);
            if pushes {
                stack.push(OpenEl {
                    name: tag.name,
                    pair,
                    lang,
                    body_start: tag.end,
                });
            } else if let Some(id) = pair {
                blocks.push(Block {
                    lang: lang.unwrap_or_default(),
                    id,
                    inner: String::new(),
                });
            }
        }
        i = tag.end;
    }
    if let Some(open) = stack.last() {
        return Err(format!("unclosed <{}>", open.name));
    }
    refs.extend(css_references(html));
    Ok(Walk {
        blocks,
        refs,
        script,
        script_src,
        stylesheet,
        unpaired_lang,
        root_lang,
    })
}

struct Tag {
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: BTreeMap<String, String>,
    end: usize,
}

fn parse_tag(html: &str, start: usize) -> Result<Tag, String> {
    let bytes = html.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return Err("truncated tag".into());
    }
    let closing = if bytes[i] == b'/' {
        i += 1;
        true
    } else {
        false
    };
    let name_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if name_start == i {
        return Err(format!("tag without a name at {start}"));
    }
    let name = html[name_start..i].to_ascii_lowercase();
    let mut attrs = BTreeMap::new();
    let mut self_closing = false;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("unclosed <{name}>"));
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            self_closing = true;
            i += 1;
            continue;
        }
        let attr_start = i;
        while i < bytes.len() && is_attr_name(bytes[i]) {
            i += 1;
        }
        if attr_start == i {
            return Err(format!("bad attribute in <{name}> at {start}"));
        }
        let attr = html[attr_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                return Err(format!("attribute {attr} has no value"));
            }
            read_attr_value(html, &mut i)?
        } else {
            String::new()
        };
        attrs.insert(attr, value);
    }
    Ok(Tag {
        name,
        closing,
        self_closing,
        attrs,
        end: i,
    })
}

fn read_attr_value(html: &str, i: &mut usize) -> Result<String, String> {
    let bytes = html.as_bytes();
    let at = *i;
    if bytes[at] == b'"' || bytes[at] == b'\'' {
        let quote = bytes[at];
        *i += 1;
        let start = *i;
        while *i < bytes.len() && bytes[*i] != quote {
            *i += 1;
        }
        if *i >= bytes.len() {
            return Err("unclosed attribute value".into());
        }
        let value = html[start..*i].to_string();
        *i += 1;
        return Ok(value);
    }
    let start = *i;
    while *i < bytes.len() && !bytes[*i].is_ascii_whitespace() && bytes[*i] != b'>' {
        *i += 1;
    }
    Ok(html[start..*i].to_string())
}

fn is_attr_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b':'
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Extracts `src=`, `href=`, `url(` and `@import` values, in source order.
fn extract_references(html: &str) -> Result<Vec<Reference>, String> {
    Ok(walk(html)?.refs)
}

fn css_references(html: &str) -> Vec<Reference> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"url(") && (i == 0 || !is_attr_name(bytes[i - 1])) {
            out.push(Reference {
                kind: RefKind::Url,
                value: read_css_url(&lower, i + 4),
            });
            i += 4;
            continue;
        }
        if bytes[i..].starts_with(b"@import") && (i == 0 || !is_attr_name(bytes[i - 1])) {
            out.push(Reference {
                kind: RefKind::Import,
                value: read_css_import(&lower, i + "@import".len()),
            });
            i += "@import".len();
            continue;
        }
        i += 1;
    }
    out
}

fn read_css_url(css: &str, mut i: usize) -> String {
    let bytes = css.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return String::new();
    }
    if bytes[i] == b'"' || bytes[i] == b'\'' {
        let quote = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        return css[start..i].trim().to_string();
    }
    let start = i;
    while i < bytes.len() && bytes[i] != b')' {
        i += 1;
    }
    css[start..i].trim().to_string()
}

fn read_css_import(css: &str, mut i: usize) -> String {
    let bytes = css.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
        let quote = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        return css[start..i].trim().to_string();
    }
    if bytes.get(i..).is_some_and(|rest| rest.starts_with(b"url(")) {
        return read_css_url(css, i + 4);
    }
    let start = i;
    while i < bytes.len() && bytes[i] != b';' && bytes[i] != b'\n' {
        i += 1;
    }
    css[start..i].trim().to_string()
}

fn reference_error(refs: &[Reference]) -> Option<String> {
    for reference in refs {
        match reference.kind {
            RefKind::Src => {
                return Some(format!("src loads a resource ({})", reference.value));
            }
            RefKind::Url => {
                return Some(format!("url() loads a resource ({})", reference.value));
            }
            RefKind::Import => {
                return Some(format!("@import loads a resource ({})", reference.value));
            }
            RefKind::Href => {
                if let Err(err) = locate_href(&reference.value) {
                    return Some(format!("href {} ({err})", reference.value));
                }
            }
        }
    }
    None
}

fn locate_href(value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') || value.starts_with('?') {
        return Ok(());
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(value, "https://") {
        return allow_repo(rest);
    }
    if let Some(rest) = strip_prefix_ignore_ascii_case(value, "http://") {
        return allow_repo(rest);
    }
    if let Some(rest) = value.strip_prefix("//") {
        return allow_repo(rest);
    }
    if value.contains(':') {
        return Err(format!("unsupported scheme in {value}"));
    }
    Ok(())
}

fn allow_repo(rest: &str) -> Result<(), String> {
    if rest.is_empty() {
        return Err("missing host".into());
    }
    let (host_raw, path_raw) = match rest.find('/') {
        Some(split) => (&rest[..split], &rest[split..]),
        None => (rest, "/"),
    };
    let host_raw = host_raw.split(['?', '#']).next().unwrap_or(host_raw);
    let host_raw = host_raw.rsplit('@').next().unwrap_or(host_raw);
    let host = host_raw.split(':').next().unwrap_or(host_raw);
    let path = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
    if !host.eq_ignore_ascii_case("github.com") {
        return Err(format!("host {host}"));
    }
    if path != "/yujikiriki/wame" && !path.starts_with("/yujikiriki/wame/") {
        return Err(format!("path {path}"));
    }
    Ok(())
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = value.as_bytes();
    let prefix_bytes = prefix.as_bytes();
    if bytes.len() >= prefix_bytes.len()
        && bytes[..prefix_bytes.len()].eq_ignore_ascii_case(prefix_bytes)
    {
        Some(&value[prefix_bytes.len()..])
    } else {
        None
    }
}

fn pair_problem(walk: &Walk) -> Option<String> {
    if !walk.unpaired_lang.is_empty() {
        return Some(format!(
            "lang without data-pair on {}",
            walk.unpaired_lang.join(", ")
        ));
    }
    let en = ids_for(&walk.blocks, "en");
    let es = ids_for(&walk.blocks, "es");
    if en.is_empty() {
        return Some("no English blocks".into());
    }
    if en != es {
        return Some(format!("pair order en={en:?} es={es:?}"));
    }
    let mut seen = BTreeSet::new();
    for id in &en {
        if id.is_empty() {
            return Some("empty data-pair id".into());
        }
        if !seen.insert(id.as_str()) {
            return Some(format!("duplicate data-pair {id}"));
        }
    }
    for block in &walk.blocks {
        if block.lang != "en" && block.lang != "es" {
            return Some(format!("unexpected lang {}", block.lang));
        }
    }
    None
}

fn ids_for(blocks: &[Block], lang: &str) -> Vec<String> {
    blocks
        .iter()
        .filter(|block| block.lang == lang)
        .map(|block| block.id.clone())
        .collect()
}

fn text_for(blocks: &[Block], lang: &str) -> String {
    let mut text = String::new();
    for block in blocks {
        if block.lang == lang {
            text.push_str(&block.inner);
            text.push('\n');
        }
    }
    text
}

fn count_token(text: &str, token: &str) -> usize {
    let mut count = 0;
    let mut start = 0;
    while let Some(pos) = text[start..].find(token) {
        let at = start + pos;
        let before_ok = text[..at]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_token_char(ch));
        let after_ok = text[at + token.len()..]
            .chars()
            .next()
            .is_none_or(|ch| !is_token_char(ch));
        if before_ok && after_ok {
            count += 1;
        }
        start = at + token.len();
    }
    count
}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn list_items(inner: &str) -> usize {
    let mut count = 0;
    let mut start = 0;
    while let Some(pos) = inner[start..].find("<li") {
        let at = start + pos;
        let next = inner.as_bytes().get(at + 3).copied();
        if next.is_none_or(|byte| byte.is_ascii_whitespace() || byte == b'>' || byte == b'/') {
            count += 1;
        }
        start = at + 3;
    }
    count
}

fn block_with<'a>(blocks: &'a [Block], lang: &str, needle: &str) -> &'a Block {
    blocks
        .iter()
        .find(|block| block.lang == lang && block.inner.contains(needle))
        .unwrap_or_else(|| panic!("no {lang} block contains {needle}"))
}

/// `Ok(n)` when every `localStorage` identifier sits inside a `try` block.
fn storage_accesses(script: &str) -> Result<usize, String> {
    let bytes = script.as_bytes();
    let mut i = 0;
    let mut mode = Scan::Code;
    let mut stack: Vec<bool> = Vec::new();
    let mut pending_try = false;
    let mut found = 0;
    while i < bytes.len() {
        match mode {
            Scan::Code => {
                if bytes[i] == b'"' {
                    mode = Scan::Double;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'\'' {
                    mode = Scan::Single;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'`' {
                    mode = Scan::Template;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
                    mode = Scan::Line;
                    i += 2;
                    continue;
                }
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    mode = Scan::Block;
                    i += 2;
                    continue;
                }
                if is_ident_start(bytes[i]) {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    let word = &script[start..i];
                    if word == "try" {
                        pending_try = true;
                    } else {
                        if word == "localStorage" && !stack.iter().any(|inside| *inside) {
                            return Err(format!("localStorage at byte {start} is outside try"));
                        }
                        if word == "localStorage" {
                            found += 1;
                        }
                        pending_try = false;
                    }
                    continue;
                }
                if bytes[i] == b'{' {
                    stack.push(pending_try);
                    pending_try = false;
                    i += 1;
                    continue;
                }
                if bytes[i] == b'}' {
                    stack.pop();
                    pending_try = false;
                    i += 1;
                    continue;
                }
                if !bytes[i].is_ascii_whitespace() {
                    pending_try = false;
                }
                i += 1;
            }
            Scan::Double => i = skip_string(bytes, i, b'"'),
            Scan::Single => i = skip_string(bytes, i, b'\''),
            Scan::Template => i = skip_string(bytes, i, b'`'),
            Scan::Line => {
                if bytes[i] == b'\n' {
                    mode = Scan::Code;
                }
                i += 1;
            }
            Scan::Block => {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    mode = Scan::Code;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        if matches!(mode, Scan::Double | Scan::Single | Scan::Template) {
            mode = Scan::Code;
        }
    }
    Ok(found)
}

enum Scan {
    Code,
    Double,
    Single,
    Template,
    Line,
    Block,
}

fn skip_string(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_ident_continue(byte: u8) -> bool {
    is_ident_start(byte) || byte.is_ascii_digit()
}

fn squash(text: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

fn rem_max_widths(html: &str) -> Vec<f64> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut widths = Vec::new();
    let mut start = 0;
    while let Some(pos) = lower[start..].find("max-width") {
        let at = start + pos;
        let after = at + "max-width".len();
        let bounded = (at == 0 || !is_css_ident(bytes[at - 1]))
            && (after >= bytes.len() || !is_css_ident(bytes[after]));
        if bounded {
            let rest = lower[after..].trim_start();
            if let Some(rest) = rest.strip_prefix(':')
                && let Some(width) = parse_rem(rest.trim_start())
            {
                widths.push(width);
            }
        }
        start = after;
    }
    widths
}

fn css_rem(html: &str, property: &str) -> Option<f64> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(pos) = lower[start..].find(property) {
        let at = start + pos;
        let after = at + property.len();
        let bounded = (at == 0 || !is_css_ident(bytes[at - 1]))
            && (after >= bytes.len() || !is_css_ident(bytes[after]));
        if bounded {
            let rest = lower[after..].trim_start();
            if let Some(rest) = rest.strip_prefix(':') {
                return parse_rem(rest.trim_start());
            }
        }
        start = after;
    }
    None
}

fn parse_rem(text: &str) -> Option<f64> {
    let mut end = 0;
    let bytes = text.as_bytes();
    while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
        end += 1;
    }
    if end == 0 {
        return None;
    }
    let number: f64 = text[..end].parse().ok()?;
    let unit = text[end..].trim_start();
    if unit.starts_with("rem") {
        Some(number)
    } else {
        None
    }
}

fn is_css_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

fn brace_block(text: &str, from: usize) -> &str {
    let Some(open) = text[from..].find('{') else {
        panic!("missing '{{' after {from}");
    };
    let start = from + open;
    let mut depth = 0;
    for (offset, ch) in text[start..].char_indices() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return &text[start..=start + offset];
            }
        }
    }
    panic!("unbalanced brace at {start}");
}

struct CssRule {
    selector: String,
    body: String,
    in_print: bool,
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        out.push(' ');
        let Some(end) = rest[start + 2..].find("*/") else {
            break;
        };
        rest = &rest[start + 2 + end + 2..];
    }
    out.push_str(rest);
    out
}

/// Style rules outside of ignored at-rule noise. `@media print` rules are flagged.
fn style_rules(css: &str) -> Vec<CssRule> {
    let css = strip_css_comments(css);
    let bytes = css.as_bytes();
    let mut rules = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;
    let mut print_at: Option<usize> = None;
    let mut chunk_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let prelude = squash(css[chunk_start..i].trim());
            depth += 1;
            if prelude.trim_start().starts_with('@') {
                let lower = prelude.to_ascii_lowercase();
                if lower.contains("@media") && lower.contains("print") && print_at.is_none() {
                    print_at = Some(depth);
                }
                chunk_start = i + 1;
                i += 1;
                continue;
            }
            if prelude.is_empty() {
                chunk_start = i + 1;
                i += 1;
                continue;
            }
            let body_start = i + 1;
            let opened_at = depth;
            let mut inner = depth;
            let mut j = i + 1;
            let mut closed = false;
            while j < bytes.len() {
                if bytes[j] == b'{' {
                    inner += 1;
                } else if bytes[j] == b'}' {
                    inner -= 1;
                    if inner + 1 == opened_at {
                        rules.push(CssRule {
                            selector: prelude,
                            body: squash(css[body_start..j].trim()),
                            in_print: print_at.is_some(),
                        });
                        depth = inner;
                        i = j + 1;
                        chunk_start = i;
                        closed = true;
                        break;
                    }
                }
                j += 1;
            }
            if !closed {
                break;
            }
            continue;
        }
        if bytes[i] == b'}' {
            if print_at == Some(depth) {
                print_at = None;
            }
            depth = depth.saturating_sub(1);
            chunk_start = i + 1;
        }
        i += 1;
    }
    rules
}

fn sets_display_none(body: &str) -> bool {
    let flat = squash(body);
    flat.contains("display: none") || flat.contains("display:none")
}

/// `None` when non-print `html[data-lang]…[lang=]` rules hide, no other
/// `[lang=` rule hides, and `.table-wrap` scrolls sideways.
fn hiding_problem(css: &str) -> Option<String> {
    let rules = style_rules(css);
    let mut saw_hide = false;
    for rule in &rules {
        let mentions_lang = rule.selector.contains("[lang=");
        let under_html = rule.selector.contains("html[data-lang");
        let none = sets_display_none(&rule.body);
        if !rule.in_print && under_html && mentions_lang {
            if !none {
                return Some(format!(
                    "non-print `{}` must set display: none (body: {})",
                    rule.selector, rule.body
                ));
            }
            saw_hide = true;
        }
        if mentions_lang && none && !rule.in_print && !under_html {
            return Some(format!(
                "`{}` hides a language outside html[data-lang] and outside print",
                rule.selector
            ));
        }
    }
    if !saw_hide {
        return Some("no non-print html[data-lang] [lang=] rule sets display: none".into());
    }
    let scrolls = rules.iter().any(|rule| {
        rule.selector
            .split(',')
            .any(|part| part.trim() == ".table-wrap")
            && rule.body.contains("overflow-x: auto")
    });
    if !scrolls {
        return Some(".table-wrap is missing overflow-x: auto".into());
    }
    None
}

fn style_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<style").expect("style element");
    let open = start + html[start..].find('>').expect("style tag") + 1;
    let close = open + lower[open..].find("</style>").expect("style close");
    html[open..close].to_string()
}

fn code_texts(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut texts = Vec::new();
    let mut start = 0;
    while let Some(rel) = lower[start..].find("<code") {
        let at = start + rel;
        let Some(gt) = html[at..].find('>') else {
            break;
        };
        let content = at + gt + 1;
        let Some(end_rel) = lower[content..].find("</code>") else {
            break;
        };
        texts.push(html[content..content + end_rel].trim().to_string());
        start = content + end_rel + "</code>".len();
    }
    texts
}

fn part_one_text(blocks: &[Block], lang: &str, part_two: &str) -> String {
    let mut text = String::new();
    for block in blocks.iter().filter(|block| block.lang == lang) {
        if block.inner.contains(part_two) {
            break;
        }
        text.push_str(&block.inner);
    }
    text
}

fn document(body: &str) -> String {
    format!("<!DOCTYPE html><html lang=\"en\"><body>{body}</body></html>")
}

#[test]
fn foreign_href_is_rejected() {
    let html = document("<a href=\"https://evil.example/x\">x</a>");
    let walked = walk(&html).expect("fixture");
    assert!(reference_error(&walked.refs).is_some());
}

#[test]
fn repo_href_is_allowed() {
    let html = document("<a href=\"https://github.com/yujikiriki/wame\">wame</a>");
    let walked = walk(&html).expect("fixture");
    assert_eq!(reference_error(&walked.refs), None);
}

#[test]
fn lookalike_repo_links_are_rejected() {
    let hrefs = [
        "https://github.com/yujikiriki/wame.evil",
        "https://github.com/yujikiriki/wame-extra",
        "https://github.com/other/wame",
        "https://www.github.com/yujikiriki/wame",
        "https://yujikiriki.github.io/wame/",
    ];
    for href in hrefs {
        let html = document(&format!("<a href=\"{href}\">x</a>"));
        let walked = walk(&html).unwrap_or_else(|err| panic!("{href}: {err}"));
        assert!(
            reference_error(&walked.refs).is_some(),
            "{href} must be forbidden, got {:?}",
            walked
                .refs
                .iter()
                .map(|reference| reference.value.as_str())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn src_url_and_import_are_rejected() {
    let samples = [
        "<img src=\"mark.png\" alt=\"\">",
        "<script src=\"app.js\"></script>",
        "<style>@import \"https://fonts.example/a.css\";</style>",
        "<style>body { background: url(\"https://cdn.example/a.png\"); }</style>",
    ];
    for sample in samples {
        let html = document(sample);
        let refs = extract_references(&html).unwrap_or_else(|err| panic!("{sample}: {err}"));
        assert!(
            reference_error(&refs).is_some(),
            "{sample} must be forbidden"
        );
    }
}

#[test]
fn unguarded_local_storage_is_rejected() {
    let script = "try { var saved = 1; } catch (err) {} localStorage.getItem(\"wame.lang\");";
    assert!(storage_accesses(script).is_err());
}

#[test]
fn guarded_local_storage_is_accepted() {
    let script = "try { localStorage.getItem(\"wame.lang\"); } catch (err) {}";
    assert_eq!(storage_accesses(script).expect("guarded"), 1);
}

#[test]
fn a_single_language_pair_is_rejected() {
    let html = document("<p lang=\"en\" data-pair=\"a\">A</p>");
    let walked = walk(&html).expect("fixture");
    assert!(pair_problem(&walked).is_some());
}

#[test]
fn matching_pairs_are_accepted() {
    let html = document("<p lang=\"en\" data-pair=\"a\">A</p><p lang=\"es\" data-pair=\"a\">B</p>");
    let walked = walk(&html).expect("fixture");
    assert_eq!(pair_problem(&walked), None);
}

#[test]
fn page_pairs_each_id_once_per_language_in_the_same_order() {
    let walked = page();
    assert_eq!(
        walked.root_lang.as_deref(),
        Some("en"),
        "html lang defaults to en"
    );
    assert_eq!(pair_problem(&walked), None);
}

#[test]
fn page_download_points_at_the_fixed_latest_link() {
    let walked = page();
    let hrefs = walked
        .refs
        .iter()
        .filter(|reference| reference.kind == RefKind::Href && reference.value == LATEST)
        .count();
    assert!(
        hrefs >= 2,
        "expected the latest link in both languages, found {hrefs}"
    );
    let english = text_for(&walked.blocks, "en");
    let spanish = text_for(&walked.blocks, "es");
    assert!(english.contains(LATEST), "English download block");
    assert!(spanish.contains(LATEST), "Spanish download block");
}

#[test]
fn page_names_the_seven_tools_in_both_languages() {
    let walked = page();
    let english = text_for(&walked.blocks, "en");
    let spanish = text_for(&walked.blocks, "es");
    for tool in TOOLS {
        assert!(
            count_token(&english, tool) >= 1,
            "English page is missing {tool}"
        );
        assert!(
            count_token(&spanish, tool) >= 1,
            "Spanish page is missing {tool}"
        );
    }
}

#[test]
fn page_has_no_forbidden_external_reference() {
    let html = read_page();
    let refs = extract_references(&html).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(reference_error(&refs), None);
}

#[test]
fn page_has_no_script_src_or_stylesheet() {
    let walked = page();
    assert!(!walked.script_src, "<script src> loads another file");
    assert!(
        !walked.stylesheet,
        "<link rel=\"stylesheet\"> loads another file"
    );
    let lower = read_page().to_ascii_lowercase();
    assert!(
        !lower.contains("<script src"),
        "script src must not appear in any case"
    );
    assert!(
        !lower.contains("rel=\"stylesheet\"") && !lower.contains("rel='stylesheet'"),
        "stylesheet link must not appear"
    );
}

#[test]
fn page_local_storage_access_is_inside_try() {
    let walked = page();
    let accesses = storage_accesses(&walked.script).expect("localStorage inside try");
    assert!(accesses >= 2, "getItem and setItem, found {accesses}");
    let get = walked
        .script
        .contains("localStorage.getItem(\"wame.lang\")")
        || walked.script.contains("localStorage.getItem('wame.lang')");
    let set = walked.script.contains("localStorage.setItem(\"wame.lang\"")
        || walked.script.contains("localStorage.setItem('wame.lang'");
    assert!(get, "stored key is wame.lang");
    assert!(set, "stored key is wame.lang");
    assert!(
        walked
            .script
            .contains("document.documentElement.dataset.lang"),
        "switch sets dataset.lang"
    );
    assert!(
        walked.script.contains("document.documentElement.lang"),
        "switch updates html lang"
    );
    assert!(
        walked.script.contains("navigator.language"),
        "first visit follows navigator.language"
    );
    let apply_at = walked.script.find("function applyLang").expect("applyLang");
    assert!(
        !brace_block(&walked.script, apply_at).contains("writeStored"),
        "loading must not store a language; only a click does"
    );
    assert!(walked.script.contains("writeStored(\"en\")"));
    assert!(walked.script.contains("writeStored(\"es\")"));
    for needle in [
        "fetch(",
        "XMLHttpRequest",
        "sendBeacon",
        "WebSocket",
        "import(",
        "http:",
        "https:",
    ] {
        assert!(!walked.script.contains(needle), "script contains {needle}");
    }
}

#[test]
fn page_style_and_language_hooks() {
    let html = read_page();
    let flat = squash(&html);
    assert!(
        flat.contains("font-variant: small-caps"),
        "small-caps headings"
    );
    assert!(
        flat.contains(
            "\"Iowan Old Style\", \"Palatino Linotype\", Palatino, Charter, Georgia, serif"
        ),
        "serif stack"
    );
    let widths = rem_max_widths(&html);
    assert!(
        !widths.is_empty() && widths.iter().all(|width| *width <= 36.0),
        "max-width must be at most 36rem, found {widths:?}"
    );
    let left = css_rem(&html, "padding-left").unwrap_or(0.0);
    let right = css_rem(&html, "padding-right").unwrap_or(0.0);
    assert!(
        left >= 1.0 && right >= 1.0,
        "side padding must be at least 1rem, left={left} right={right}"
    );
    assert!(flat.contains("prefers-color-scheme: dark"), "dark palette");
    assert!(flat.contains("@media print"), "print styles");
    assert!(flat.contains("html[data-lang]"), "language hiding rule");
    assert!(flat.contains("navigator.language"), "browser language");
    let print_at = html
        .to_ascii_lowercase()
        .find("@media print")
        .expect("@media print");
    let print_css = squash(brace_block(&html, print_at));
    assert!(
        print_css.contains("lang-switch") && print_css.contains("display: none"),
        "print hides the language switch: {print_css}"
    );
    assert!(
        print_css.contains("[lang=\"en\"]") && print_css.contains("[lang=\"es\"]"),
        "print shows both languages: {print_css}"
    );
    assert!(
        print_css.contains("display: block"),
        "print shows the hidden language: {print_css}"
    );
}

#[test]
fn bare_lang_hide_is_rejected_and_data_lang_hide_is_accepted() {
    let bare = "[lang=\"en\"] { display: none; } .table-wrap { overflow-x: auto; }";
    assert!(hiding_problem(bare).is_some());
    let show = "html[data-lang=\"en\"] [lang=\"en\"] { display: block; } .table-wrap { overflow-x: auto; }";
    assert!(hiding_problem(show).is_some());
    let ok = "html[data-lang=\"en\"] [lang=\"es\"], html[data-lang=\"es\"] [lang=\"en\"] { display: none; } .table-wrap { overflow-x: auto; }";
    assert_eq!(hiding_problem(ok), None);
}

#[test]
fn page_hides_the_other_language_only_when_data_lang_is_set() {
    let html = read_page();
    assert_eq!(hiding_problem(&style_text(&html)), None);
    let switch_at = html.find("class=\"lang-switch\"").expect("language switch");
    let tag_start = html[..switch_at].rfind('<').expect("switch tag");
    let tag_end = switch_at + html[switch_at..].find('>').expect("switch end");
    let tag = &html[tag_start..=tag_end];
    assert!(
        tag.contains(" hidden"),
        "the switch starts hidden so it is absent without JavaScript: {tag}"
    );
    let script = walk(&html).expect("page").script;
    assert!(
        script.contains("removeAttribute(\"hidden\")")
            || script.contains("removeAttribute('hidden')"),
        "the script reveals the switch"
    );
}

#[test]
fn page_tools_table_is_exactly_the_seven_names() {
    let walked = page();
    let expected: BTreeSet<&str> = TOOLS.iter().copied().collect();
    for (lang, heading) in [("en", "MCP tools"), ("es", "Herramientas MCP")] {
        let block = block_with(&walked.blocks, lang, heading);
        let names = code_texts(&block.inner);
        let found: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(
            names.len(),
            TOOLS.len(),
            "{lang} tools table code cells: {names:?}"
        );
        assert_eq!(found, expected, "{lang} tools table");
    }
}

#[test]
fn page_part_one_and_part_two_sections() {
    let walked = page();
    let english = text_for(&walked.blocks, "en");
    let spanish = text_for(&walked.blocks, "es");
    for phrase in ENGLISH {
        assert!(english.contains(phrase), "English missing {phrase}");
    }
    for phrase in SPANISH {
        assert!(spanish.contains(phrase), "Spanish missing {phrase}");
    }
    let ask_en = block_with(&walked.blocks, "en", "Things to ask Claude");
    let ask_es = block_with(&walked.blocks, "es", "Qué puedes preguntarle a Claude");
    assert!(
        list_items(&ask_en.inner) >= 5,
        "five English examples, found {}",
        list_items(&ask_en.inner)
    );
    assert!(
        list_items(&ask_es.inner) >= 5,
        "five Spanish examples, found {}",
        list_items(&ask_es.inner)
    );
    let install_en = block_with(&walked.blocks, "en", "Open Anyway");
    let install_es = block_with(&walked.blocks, "es", "Open Anyway");
    assert!(
        list_items(&install_en.inner) >= 4,
        "four English install steps"
    );
    assert!(
        list_items(&install_es.inner) >= 4,
        "four Spanish install steps"
    );
    for (lang, marker) in [("en", "Technical notes"), ("es", "Notas técnicas")] {
        let part = part_one_text(&walked.blocks, lang, marker);
        for jargon in ["0700", "0600", "PATH", "stdout"] {
            assert!(
                !part.contains(jargon),
                "{lang} Part I still contains {jargon}"
            );
        }
    }
}

#[test]
fn page_glyph_is_the_36_square_mark() {
    let html = read_page();
    let lower = html.to_ascii_lowercase();
    assert!(
        !lower.contains("<img"),
        "the only image is the inline glyph"
    );
    let start = html.find("<svg").expect("inline svg");
    let end_rel = html[start..].find("</svg>").expect("svg close");
    let svg = &html[start..start + end_rel];
    assert!(
        svg.contains("viewBox=\"0 0 36 36\"") || svg.contains("viewBox='0 0 36 36'"),
        "36×36 viewBox"
    );
    assert!(svg.contains(GLYPH_RECT), "bubble rect from icon.rs");
    assert!(svg.contains(GLYPH_TAIL), "bubble tail from icon.rs");
}
