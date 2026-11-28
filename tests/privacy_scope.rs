//! Scope applied by `wa-mcp sync` against the synthetic fixture.
//!
//! Absence checks read raw `index.db` bytes. `meta.scope` stores configured
//! entries verbatim, so those checks use message text and chat names that
//! differ from the strings written into the config.

#[allow(dead_code)]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use rusqlite::{Connection, OpenFlags};
use support::fixture::{Fixture, NewMessage, Options, build, insert_message, open_writer};
use tempfile::TempDir;

const DIRECT: i64 = 0;
const GROUP: i64 = 1;
const BROADCAST: i64 = 2;

/// Group message inserted from the excluded contact. Not a config entry.
const CONTACT_GROUP_TEXT: &str = "ana-sigue-en-el-grupo";
/// Address-book name that differs from the archived chat's partner name.
const ADDRESS_BOOK_NAME: &str = "Nombre Agenda";

#[test]
fn casefolded_chat_name_excludes_only_that_chat() {
    let source = source(17);
    let broadcast = broadcast_chat(&source.chats);
    let configured = other_case(&broadcast.partner);
    let exclude = [configured.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &exclude, &[], &[]));

    assert_jids(home.path(), &jids_except(&source.chats, &broadcast.jid));
    assert_index_texts(
        home.path(),
        &texts_except(&source.messages, broadcast.pk),
        &texts_of(&source.messages, broadcast.pk),
        &exclude,
    );
    assert_names_absent(home.path(), &[&broadcast.partner], &exclude);
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
}

#[test]
fn exact_jid_excludes_only_that_chat() {
    let source = source(17);
    let group = group_chat(&source.chats);
    assert!(group.jid.contains('@'), "{}", group.jid);
    let exclude = [group.jid.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &exclude, &[], &[]));

    assert_jids(home.path(), &jids_except(&source.chats, &group.jid));
    assert_index_texts(
        home.path(),
        &texts_except(&source.messages, group.pk),
        &texts_of(&source.messages, group.pk),
        &exclude,
    );
    assert_names_absent(home.path(), &[&group.partner], &exclude);
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
}

#[test]
fn excluded_contact_drops_the_direct_chat_and_keeps_group_messages() {
    let mut source = source(17);
    let direct = direct_chat(&source.chats);
    let group = group_chat(&source.chats);
    insert_group_message(&source.fixture, group.pk, &direct.jid, CONTACT_GROUP_TEXT);
    source.messages = read_messages(&source.fixture.chat_storage);
    assert_eq!(
        chat_pk_of_text(&source.messages, CONTACT_GROUP_TEXT),
        group.pk
    );

    let contacts = [direct.jid.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &[], &contacts, &[]));

    assert_jids(home.path(), &jids_except(&source.chats, &direct.jid));
    assert_index_texts(
        home.path(),
        &texts_except(&source.messages, direct.pk),
        &texts_of(&source.messages, direct.pk),
        &contacts,
    );
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
    assert_eq!(
        sender_jid_for_text(&index_db(home.path()), CONTACT_GROUP_TEXT).as_deref(),
        Some(direct.jid.as_str())
    );
}

#[test]
fn allowlist_keeps_only_the_listed_chats() {
    let source = source(17);
    let broadcast = broadcast_chat(&source.chats);
    let archived = archived_chat(&source.chats);
    let configured = other_case(&broadcast.partner);
    let allow = [configured.as_str(), archived.jid.as_str()];
    let (home, ran) = synced(&source.fixture, scope("allowlist", &[], &[], &allow));

    let kept = [broadcast.jid.clone(), archived.jid.clone()];
    assert_jids(home.path(), &kept);
    assert_index_texts(
        home.path(),
        &texts_of(&source.messages, broadcast.pk),
        &texts_except(&source.messages, broadcast.pk),
        &allow,
    );
    assert!(
        index_contains(home.path(), &broadcast.partner),
        "broadcast name"
    );
    assert!(
        index_contains(home.path(), &archived.partner),
        "archived name"
    );
    assert_names_absent(
        home.path(),
        &[
            &group_chat(&source.chats).partner,
            &direct_chat(&source.chats).partner,
        ],
        &allow,
    );
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
    assert_eq!(summary_field(&ran.stdout, "chats"), 2);
}

#[test]
fn empty_allowlist_keeps_nothing() {
    let source = source(17);
    let (home, ran) = synced(&source.fixture, scope("allowlist", &[], &[], &[]));

    assert_jids(home.path(), &[]);
    assert_eq!(message_count(&index_db(home.path())), 0);
    assert_index_texts(home.path(), &[], &all_texts(&source.messages), &[]);
    let names: Vec<&str> = source
        .chats
        .iter()
        .map(|chat| chat.partner.as_str())
        .collect();
    assert_names_absent(home.path(), &names, &[]);
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
    assert_eq!(summary_field(&ran.stdout, "chats"), 0);
}

#[test]
fn exclusion_wins_over_allowlist() {
    let source = source(17);
    let group = group_chat(&source.chats);
    let broadcast = broadcast_chat(&source.chats);
    let excluded = other_case(&group.partner);
    let exclude = [excluded.as_str()];
    let allow = [group.partner.as_str(), broadcast.partner.as_str()];
    let (home, ran) = synced(&source.fixture, scope("allowlist", &exclude, &[], &allow));

    assert_jids(home.path(), std::slice::from_ref(&broadcast.jid));
    let mut config = exclude.to_vec();
    config.extend_from_slice(&allow);
    assert_index_texts(
        home.path(),
        &texts_of(&source.messages, broadcast.pk),
        &texts_except(&source.messages, broadcast.pk),
        &config,
    );
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
}

#[test]
fn newly_excluded_chat_disappears_on_the_next_sync() {
    let source = source(17);
    let group = group_chat(&source.chats);
    let (home, first) = synced(&source.fixture, scope("all", &[], &[], &[]));
    assert_jids(home.path(), &all_jids(&source.chats));
    assert_index_texts(home.path(), &all_texts(&source.messages), &[], &[]);
    let indexed = message_count_for_jid(&index_db(home.path()), &group.jid);
    assert!(indexed > 0, "group chat was not indexed");
    assert_eq!(summary_field(&first.stdout, "messages removed"), 0);

    let exclude = [group.jid.as_str()];
    let second = sync_with(
        home.path(),
        &source.fixture,
        scope("all", &exclude, &[], &[]),
    );
    assert_jids(home.path(), &jids_except(&source.chats, &group.jid));
    assert_eq!(message_count_for_jid(&index_db(home.path()), &group.jid), 0);
    assert_eq!(summary_field(&second.stdout, "messages removed"), indexed);
    assert_eq!(summary_field(&second.stdout, "messages added"), 0);
    assert_index_texts(
        home.path(),
        &texts_except(&source.messages, group.pk),
        &texts_of(&source.messages, group.pk),
        &exclude,
    );
    assert_names_absent(home.path(), &[&group.partner], &exclude);
    assert_scope_warnings(home.path(), &second.stdout, &[]);
}

#[test]
fn unknown_scope_name_is_warned_and_a_case_altered_jid_does_not_match() {
    let source = source(17);
    let group = group_chat(&source.chats);
    let altered = case_altered_group_jid(&group.jid);
    assert!(
        source
            .chats
            .iter()
            .all(|chat| chat.jid != altered && chat.partner != altered)
    );
    let unknown = "no-such-chat-zz";
    let exclude = [unknown, altered.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &exclude, &[], &[]));

    assert_jids(home.path(), &all_jids(&source.chats));
    assert_index_texts(home.path(), &all_texts(&source.messages), &[], &exclude);
    assert_scope_warnings(home.path(), &ran.stdout, &[unknown, altered.as_str()]);
}

#[test]
fn partner_name_does_not_match_when_the_display_name_differs() {
    let (source, archived) = source_with_distinct_address_book();
    let exclude = [archived.partner.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &exclude, &[], &[]));

    assert_jids(home.path(), &all_jids(&source.chats));
    assert_eq!(
        chat_name(&index_db(home.path()), &archived.jid).as_deref(),
        Some(ADDRESS_BOOK_NAME)
    );
    assert_scope_warnings(home.path(), &ran.stdout, &[archived.partner.as_str()]);
}

#[test]
fn excluded_chat_does_not_leave_its_partner_name_in_the_index() {
    let (source, archived) = source_with_distinct_address_book();
    let configured = other_case(ADDRESS_BOOK_NAME);
    assert_ne!(configured, archived.partner);
    let exclude = [configured.as_str()];
    let (home, ran) = synced(&source.fixture, scope("all", &exclude, &[], &[]));

    assert_jids(home.path(), &jids_except(&source.chats, &archived.jid));
    assert_names_absent(
        home.path(),
        &[&archived.partner, ADDRESS_BOOK_NAME],
        &exclude,
    );
    assert_index_texts(
        home.path(),
        &texts_except(&source.messages, archived.pk),
        &texts_of(&source.messages, archived.pk),
        &exclude,
    );
    assert_scope_warnings(home.path(), &ran.stdout, &[]);
}

struct Ran {
    stdout: String,
}

struct ScopeFile<'a> {
    mode: &'a str,
    exclude_chats: &'a [&'a str],
    exclude_contacts: &'a [&'a str],
    allow_chats: &'a [&'a str],
}

struct Source {
    _root: TempDir,
    fixture: Fixture,
    chats: Vec<ChatRow>,
    messages: Vec<MessageRow>,
}

#[derive(Clone, Debug)]
struct ChatRow {
    pk: i64,
    jid: String,
    session_type: i64,
    partner: String,
    archived: i64,
}

struct MessageRow {
    chat_pk: i64,
    text: Option<String>,
}

fn scope<'a>(
    mode: &'a str,
    exclude_chats: &'a [&'a str],
    exclude_contacts: &'a [&'a str],
    allow_chats: &'a [&'a str],
) -> ScopeFile<'a> {
    ScopeFile {
        mode,
        exclude_chats,
        exclude_contacts,
        allow_chats,
    }
}

fn source(message_count: u64) -> Source {
    let root = TempDir::new().expect("fixture dir");
    let fixture = build(
        root.path(),
        &Options {
            messages: message_count,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let chats = read_chats(&fixture.chat_storage);
    let messages = read_messages(&fixture.chat_storage);
    Source {
        _root: root,
        fixture,
        chats,
        messages,
    }
}

fn source_with_distinct_address_book() -> (Source, ChatRow) {
    let source = source(17);
    let archived = archived_chat(&source.chats);
    assert_ne!(archived.partner, ADDRESS_BOOK_NAME);
    set_address_book(&source.fixture.contacts, &archived.jid, ADDRESS_BOOK_NAME);
    (source, archived)
}

fn synced(fixture: &Fixture, scope: ScopeFile<'_>) -> (TempDir, Ran) {
    let home = TempDir::new().expect("home");
    install_preferences(home.path(), &fixture.preferences);
    let ran = sync_with(home.path(), fixture, scope);
    (home, ran)
}

fn sync_with(home: &Path, fixture: &Fixture, scope: ScopeFile<'_>) -> Ran {
    write_config(home, &fixture.chat_storage, scope);
    let ran = run_sync(home, &["sync"]);
    assert_eq!(
        ran.code, 0,
        "stderr:\n{}\nstdout:\n{}",
        ran.stderr, ran.stdout
    );
    Ran { stdout: ran.stdout }
}

fn run_sync(home: &Path, args: &[&str]) -> RanWithCode {
    let mut cmd = Command::cargo_bin("wa-mcp").expect("wa-mcp binary");
    cmd.args(args);
    cmd.env("HOME", home);
    let asserted = cmd.assert();
    let output = asserted.get_output();
    RanWithCode {
        code: output.status.code().expect("exit status"),
        stdout: String::from_utf8(output.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(output.stderr.clone()).expect("utf-8 stderr"),
    }
}

struct RanWithCode {
    code: i32,
    stdout: String,
    stderr: String,
}

fn insert_group_message(fixture: &Fixture, chat_pk: i64, from_jid: &str, text: &str) {
    let conn = open_writer(fixture).expect("writer");
    insert_message(
        &conn,
        &NewMessage {
            chat_pk,
            text: Some(text.to_string()),
            is_from_me: false,
            cocoa_date: 721_693_300.0,
            from_jid: Some(from_jid.to_string()),
            group_member: None,
            message_type: Some(0),
            stanza_id: None,
            push_name: None,
            media_item: None,
            parent_message: None,
        },
    )
    .expect("group message");
}

fn set_address_book(contacts: &Path, jid: &str, name: &str) {
    let conn = Connection::open(contacts).expect("contacts");
    let changed = conn
        .execute(
            "INSERT INTO \"ZWAADDRESSBOOKCONTACT\" (\"ZWHATSAPPID\", \"ZFULLNAME\") VALUES (?1, ?2)",
            rusqlite::params![jid, name],
        )
        .expect("insert address book");
    assert_eq!(changed, 1);
}

fn write_config(home: &Path, source: &Path, scope: ScopeFile<'_>) {
    let dir = create_app_dir(home);
    let path = toml_basic(&source.display().to_string());
    let text = format!(
        "[source]\npath = {path}\n\n[scope]\nmode = {}\nexclude_chats = {}\nexclude_contacts = {}\nallow_chats = {}\n",
        toml_basic(scope.mode),
        toml_array(scope.exclude_chats),
        toml_array(scope.exclude_contacts),
        toml_array(scope.allow_chats),
    );
    fs::write(dir.join("config.toml"), text).expect("config");
}

fn install_preferences(home: &Path, plist: &Path) {
    let dest = home
        .join("Library")
        .join("Group Containers")
        .join("group.net.whatsapp.WhatsApp.shared")
        .join("Library")
        .join("Preferences")
        .join("group.net.whatsapp.WhatsApp.shared.plist");
    fs::create_dir_all(dest.parent().expect("preferences parent")).expect("preferences dir");
    fs::copy(plist, &dest).expect("copy plist");
}

fn create_app_dir(home: &Path) -> PathBuf {
    wa_mcp::cli::paths::create_app_dir_in(home).expect("app dir")
}

fn index_db(home: &Path) -> PathBuf {
    wa_mcp::cli::paths::app_dir_in(home).join("index.db")
}

fn other_case(name: &str) -> String {
    let upper = name.to_uppercase();
    assert_ne!(upper, name, "need a different case for {name}");
    upper
}

fn case_altered_group_jid(jid: &str) -> String {
    let suffix = "@g.us";
    assert!(jid.ends_with(suffix), "{jid}");
    let altered = format!("{}@G.US", &jid[..jid.len() - suffix.len()]);
    assert_ne!(altered, jid);
    altered
}

fn direct_chat(chats: &[ChatRow]) -> ChatRow {
    one(
        chats,
        |chat| chat.session_type == DIRECT && chat.archived == 0,
        "direct",
    )
}

fn group_chat(chats: &[ChatRow]) -> ChatRow {
    one(chats, |chat| chat.session_type == GROUP, "group")
}

fn broadcast_chat(chats: &[ChatRow]) -> ChatRow {
    one(chats, |chat| chat.session_type == BROADCAST, "broadcast")
}

fn archived_chat(chats: &[ChatRow]) -> ChatRow {
    one(chats, |chat| chat.archived != 0, "archived")
}

fn one(chats: &[ChatRow], pred: impl Fn(&ChatRow) -> bool, label: &str) -> ChatRow {
    let matched: Vec<ChatRow> = chats.iter().filter(|chat| pred(chat)).cloned().collect();
    assert_eq!(matched.len(), 1, "{label}: {matched:?}");
    matched.into_iter().next().expect(label)
}

fn jids_except(chats: &[ChatRow], drop: &str) -> Vec<String> {
    chats
        .iter()
        .filter(|chat| chat.jid != drop)
        .map(|chat| chat.jid.clone())
        .collect()
}

fn all_jids(chats: &[ChatRow]) -> Vec<String> {
    chats.iter().map(|chat| chat.jid.clone()).collect()
}

fn texts_of(messages: &[MessageRow], pk: i64) -> Vec<String> {
    texts_where(messages, |message| message.chat_pk == pk)
}

fn texts_except(messages: &[MessageRow], pk: i64) -> Vec<String> {
    texts_where(messages, |message| message.chat_pk != pk)
}

fn all_texts(messages: &[MessageRow]) -> Vec<String> {
    texts_where(messages, |_| true)
}

fn texts_where(messages: &[MessageRow], pred: impl Fn(&MessageRow) -> bool) -> Vec<String> {
    messages
        .iter()
        .filter(|message| pred(message))
        .filter_map(|message| message.text.clone())
        .filter(|text| !text.is_empty())
        .collect()
}

fn chat_pk_of_text(messages: &[MessageRow], text: &str) -> i64 {
    let mut pks: Vec<i64> = messages
        .iter()
        .filter(|message| message.text.as_deref() == Some(text))
        .map(|message| message.chat_pk)
        .collect();
    pks.sort_unstable();
    pks.dedup();
    assert_eq!(pks.len(), 1, "{text}");
    pks[0]
}

fn assert_jids(home: &Path, expected: &[String]) {
    let mut want = expected.to_vec();
    want.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(chat_jids(&index_db(home)), want);
}

fn assert_index_texts(home: &Path, present: &[String], absent: &[String], config: &[&str]) {
    let blockers = blockers(config);
    let present_markers = usable(present, &blockers, absent);
    let absent_markers = usable(absent, &blockers, present);
    if !present.is_empty() {
        assert!(
            !present_markers.is_empty(),
            "kept texts are not usable as byte markers: {present:?}"
        );
    }
    if !absent.is_empty() {
        assert!(
            !absent_markers.is_empty(),
            "excluded texts are not usable as byte markers: {absent:?}"
        );
    }
    for marker in &present_markers {
        assert!(
            index_contains(home, marker),
            "missing kept text {marker}\nblockers: {blockers:?}"
        );
    }
    for marker in &absent_markers {
        assert!(
            !index_contains(home, marker),
            "excluded text still in index: {marker}"
        );
    }
}

fn assert_names_absent(home: &Path, names: &[&str], config: &[&str]) {
    assert!(!names.is_empty());
    for name in names {
        for entry in config {
            assert!(
                !entry.contains(name),
                "config entry {entry:?} contains name {name:?}"
            );
        }
        assert!(!index_contains(home, name), "name still in index: {name}");
    }
}

fn usable(candidates: &[String], blockers: &[String], others: &[String]) -> Vec<String> {
    candidates
        .iter()
        .filter(|candidate| {
            blockers
                .iter()
                .all(|blocker| !blocker.contains(candidate.as_str()))
                && others
                    .iter()
                    .all(|other| !other.contains(candidate.as_str()))
        })
        .cloned()
        .collect()
}

fn blockers(config: &[&str]) -> Vec<String> {
    let mut blockers = Vec::new();
    for entry in config {
        blockers.push((*entry).to_string());
    }
    blockers.extend(
        [
            "all",
            "allowlist",
            "exclude_chats",
            "exclude_contacts",
            "allow_chats",
            "mode",
        ]
        .into_iter()
        .map(str::to_string),
    );
    blockers
}

fn assert_scope_warnings(home: &Path, stdout: &str, entries: &[&str]) {
    let mut want: Vec<String> = entries
        .iter()
        .map(|entry| format!("unknown scope name: {entry}"))
        .collect();
    want.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(
        scope_warnings(&stdout_warnings(stdout)),
        want,
        "stdout:\n{stdout}"
    );
    assert_eq!(scope_warnings(&stored_warnings(&index_db(home))), want);
}

fn scope_warnings(warnings: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = warnings
        .iter()
        .filter(|warning| warning.starts_with("unknown scope name:"))
        .cloned()
        .collect();
    lines.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    lines
}

fn stdout_warnings(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("warning: "))
        .map(str::to_string)
        .collect()
}

fn summary_field(stdout: &str, key: &str) -> i64 {
    let prefix = format!("{key}: ");
    let mut found = None;
    for line in stdout.lines() {
        if let Some(value) = line.strip_prefix(&prefix) {
            assert!(found.is_none(), "duplicate summary field {key}");
            found = Some(
                value
                    .parse::<i64>()
                    .unwrap_or_else(|_| panic!("bad {key}: {value}")),
            );
        }
    }
    found.unwrap_or_else(|| panic!("missing {key} in\n{stdout}"))
}

fn index_contains(home: &Path, needle: &str) -> bool {
    assert!(!needle.is_empty());
    let db = index_db(home);
    let mut found = file_contains(&db, needle);
    for suffix in ["-wal", "-shm"] {
        let path = sidecar(&db, suffix);
        if path.is_file() {
            found |= file_contains(&path, needle);
        }
    }
    found
}

fn file_contains(path: &Path, needle: &str) -> bool {
    let bytes = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let needle = needle.as_bytes();
    bytes.windows(needle.len()).any(|window| window == needle)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn chat_jids(index: &Path) -> Vec<String> {
    let conn = open_read(index);
    let mut stmt = conn.prepare("SELECT jid FROM chat").expect("chats");
    let mut jids = stmt
        .query_map([], |row| row.get(0))
        .expect("jid rows")
        .collect::<Result<Vec<String>, _>>()
        .expect("jids");
    jids.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    jids
}

fn chat_name(index: &Path, jid: &str) -> Option<String> {
    let conn = open_read(index);
    conn.query_row(
        "SELECT name FROM chat WHERE jid = ?1",
        rusqlite::params![jid],
        |row| row.get(0),
    )
    .ok()
}

fn message_count(index: &Path) -> i64 {
    let conn = open_read(index);
    conn.query_row("SELECT COUNT(*) FROM message", [], |row| row.get(0))
        .expect("message count")
}

fn message_count_for_jid(index: &Path, jid: &str) -> i64 {
    let conn = open_read(index);
    conn.query_row(
        "SELECT COUNT(*) FROM message \
         JOIN chat ON chat.id = message.chat_id \
         WHERE chat.jid = ?1",
        rusqlite::params![jid],
        |row| row.get(0),
    )
    .expect("messages for chat")
}

fn sender_jid_for_text(index: &Path, text: &str) -> Option<String> {
    let conn = open_read(index);
    conn.query_row(
        "SELECT sender_jid FROM message WHERE text = ?1",
        rusqlite::params![text],
        |row| row.get(0),
    )
    .unwrap_or_else(|err| panic!("sender of {text}: {err}"))
}

fn stored_warnings(index: &Path) -> Vec<String> {
    let conn = open_read(index);
    let json: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'warnings'", [], |row| {
            row.get(0)
        })
        .expect("warnings meta");
    serde_json::from_str(&json).expect("warnings json")
}

fn read_chats(database: &Path) -> Vec<ChatRow> {
    let conn = open_read(database);
    let mut stmt = conn
        .prepare(
            "SELECT \"Z_PK\", \"ZCONTACTJID\", \"ZSESSIONTYPE\", \"ZPARTNERNAME\", \"ZARCHIVED\" \
             FROM \"ZWACHATSESSION\" ORDER BY \"Z_PK\"",
        )
        .expect("chats");
    stmt.query_map([], |row| {
        Ok(ChatRow {
            pk: row.get(0)?,
            jid: row.get(1)?,
            session_type: row.get(2)?,
            partner: row.get(3)?,
            archived: row.get(4)?,
        })
    })
    .expect("chat rows")
    .collect::<Result<Vec<_>, _>>()
    .expect("chats")
}

fn read_messages(database: &Path) -> Vec<MessageRow> {
    let conn = open_read(database);
    let mut stmt = conn
        .prepare("SELECT \"ZCHATSESSION\", \"ZTEXT\" FROM \"ZWAMESSAGE\" ORDER BY \"Z_PK\"")
        .expect("messages");
    stmt.query_map([], |row| {
        Ok(MessageRow {
            chat_pk: row.get(0)?,
            text: row.get(1)?,
        })
    })
    .expect("message rows")
    .collect::<Result<Vec<_>, _>>()
    .expect("messages")
}

fn open_read(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|err| panic!("open {}: {err}", path.display()))
}

fn toml_array(values: &[&str]) -> String {
    let mut out = String::from("[");
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&toml_basic(value));
    }
    out.push(']');
    out
}

fn toml_basic(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            other if other.is_control() => {
                out.push_str(&format!("\\u{:04X}", u32::from(other)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
