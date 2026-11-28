//! In-process `list_contacts` and `get_stats` (FR-020, FR-021, FR-024..026, FR-037..039).

use std::fs::File;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;
use time::{OffsetDateTime, UtcOffset};
use wa_mcp::index::open_writer;
use wa_mcp::index::time::to_iso;
use wa_mcp::mcp::cursor;
use wa_mcp::mcp::page::Limits;
use wa_mcp::mcp::server::Server;

const BODY: &str = "UNIQUE_BODY_z9";
const GAP_6H: i64 = 6 * 3600;

fn wide_limits() -> Limits {
    Limits {
        max_messages_per_call: 200,
        max_chars_per_call: 40_000,
    }
}

fn open_db(seed: impl FnOnce(&Connection)) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("index.db");
    let conn = open_writer(&path).expect("index");
    seed(&conn);
    drop(conn);
    (dir, path)
}

fn server_at(dir: &Path, index: &Path, limits: Limits, label: &str, hash_queries: bool) -> Server {
    let audit = dir.join(format!("audit-{label}.jsonl"));
    let file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(&audit)
        .expect("audit file");
    Server::new(index, limits, file, hash_queries)
}

fn payload(result: &CallToolResult) -> (bool, Value, usize) {
    let copies = result.content.len() + usize::from(result.structured_content.is_some());
    assert_eq!(copies, 1, "the bounded JSON is sent once");
    assert_eq!(result.content.len(), 1);
    let text = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .map(|text| text.text.as_str())
        .expect("text content");
    let value: Value = serde_json::from_str(text).expect("json");
    (result.is_error == Some(true), value, text.chars().count())
}

fn error_text(result: &CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true));
    assert!(result.structured_content.is_none());
    result
        .content
        .first()
        .and_then(|block| block.as_text())
        .map(|text| text.text.clone())
        .expect("error text")
}

fn insert_chat(conn: &Connection, id: i64, jid: &str, name: &str, kind: &str) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind) VALUES (?1, ?2, ?3, ?4)",
        (id, jid, name, kind),
    )
    .expect("chat");
}

fn insert_person(conn: &Connection, jid: &str, name: Option<&str>, phone: Option<&str>) {
    conn.execute(
        "INSERT INTO person (jid, name, phone, is_me) VALUES (?1, ?2, ?3, 0)",
        (jid, name, phone),
    )
    .expect("person");
}

fn insert_message(
    conn: &Connection,
    id: i64,
    chat_id: i64,
    ts: i64,
    outgoing: bool,
    sender: Option<&str>,
) {
    conn.execute(
        "INSERT INTO message (id, chat_id, ts, sender_jid, outgoing, kind, text, deleted) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'text', ?6, 0)",
        (id, chat_id, ts, sender, i64::from(outgoing), BODY),
    )
    .expect("message");
}

fn jids_of(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["jid"].as_str().expect("jid").to_string())
        .collect()
}

fn group_ids(stats: &Value) -> Vec<i64> {
    stats["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|group| group["key"]["chat"]["id"].as_i64().expect("chat id"))
        .collect()
}

fn group_jids(stats: &Value) -> Vec<String> {
    stats["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|group| {
            group["key"]["contact"]["jid"]
                .as_str()
                .expect("contact jid")
                .to_string()
        })
        .collect()
}

/// Local hour, Monday-first weekday, and `YYYY-MM`, from civil time rather than SQL.
fn local_bucket(ts: i64) -> (usize, usize, String) {
    let utc = OffsetDateTime::from_unix_timestamp(ts).expect("timestamp");
    let offset = UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC);
    let local = utc.checked_to_offset(offset).expect("local civil time");
    let month = format!("{:04}-{:02}", local.year(), u8::from(local.month()));
    (
        usize::from(local.hour()),
        usize::from(local.weekday().number_days_from_monday()),
        month,
    )
}

fn assert_no_message_text(value: &Value) {
    let text = value.to_string();
    assert!(!text.contains(BODY), "{value}");
}

async fn list_contacts(server: &Server, body: Value) -> (bool, Value, usize) {
    let params = serde_json::from_value(body).expect("params");
    payload(&server.list_contacts(Parameters(params)).await)
}

async fn get_stats(server: &Server, body: Value) -> (bool, Value, usize) {
    let params = serde_json::from_value(body).expect("params");
    payload(&server.get_stats(Parameters(params)).await)
}

fn seed_contacts(conn: &Connection) {
    insert_person(
        conn,
        "ana@s.whatsapp.net",
        Some("Ana Gómez"),
        Some("3005551212"),
    );
    insert_person(conn, "bea@s.whatsapp.net", Some("Beatriz"), None);
    insert_person(conn, "noname@s.whatsapp.net", None, None);
    insert_person(conn, "me@s.whatsapp.net", Some("Myself"), None);
    insert_person(conn, "ghost@s.whatsapp.net", Some("Ghost"), Some("000"));
    insert_chat(conn, 1, "ana@s.whatsapp.net", "Book Club", "direct");
    insert_chat(conn, 2, "group-neighbors", "Neighbors", "group");
    insert_chat(conn, 3, "group-alumni", "Alumni", "group");
    insert_chat(conn, 4, "bea@s.whatsapp.net", "Beatriz", "direct");
    insert_message(conn, 1, 2, 1_700_000_000, false, Some("ana@s.whatsapp.net"));
    insert_message(conn, 2, 3, 1_700_000_100, false, Some("ana@s.whatsapp.net"));
    insert_message(
        conn,
        3,
        4,
        1_700_000_200,
        false,
        Some("noname@s.whatsapp.net"),
    );
    insert_message(conn, 4, 1, 1_700_000_300, true, None);
    insert_message(conn, 5, 2, 1_700_000_400, true, None);
}

fn contact_by_jid<'a>(page: &'a Value, jid: &str) -> &'a Value {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["jid"] == jid)
        .unwrap_or_else(|| panic!("missing {jid} in {page}"))
}

#[tokio::test(flavor = "current_thread")]
async fn list_contacts_returns_every_chat_for_a_name_substring() {
    let (dir, index) = open_db(seed_contacts);
    let server = server_at(dir.path(), &index, wide_limits(), "contacts", false);
    let (is_error, page, _) = list_contacts(&server, json!({"query": "góm"})).await;
    assert!(!is_error, "{page}");
    assert_eq!(page["truncated"], false);
    assert!(page.get("next_cursor").is_none());
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{page}");
    let ana = &items[0];
    assert_eq!(ana["jid"], "ana@s.whatsapp.net");
    assert_eq!(ana["name"], "Ana Gómez");
    assert_eq!(ana["phone"], "3005551212");
    let chats = ana["chats"].as_array().expect("chats");
    let chat_ids: Vec<i64> = chats
        .iter()
        .map(|chat| chat["id"].as_i64().expect("id"))
        .collect();
    assert_eq!(chat_ids, vec![3, 1, 2], "{chats:?}");
    assert_eq!(chats[0]["name"], "Alumni");
    assert_eq!(chats[1]["name"], "Book Club");
    assert_eq!(chats[2]["name"], "Neighbors");
    assert_no_message_text(&page);
    insta::assert_json_snapshot!("list_contacts_ana", page);

    let (is_error, none, _) = list_contacts(&server, json!({"query": "gomez"})).await;
    assert!(!is_error, "{none}");
    assert_eq!(jids_of(&none), Vec::<String>::new());

    let (is_error, all, _) = list_contacts(&server, json!({})).await;
    assert!(!is_error, "{all}");
    assert_eq!(
        jids_of(&all),
        vec![
            "noname@s.whatsapp.net".to_string(),
            "ana@s.whatsapp.net".to_string(),
            "bea@s.whatsapp.net".to_string(),
        ]
    );
    let unnamed = contact_by_jid(&all, "noname@s.whatsapp.net");
    assert_eq!(unnamed["name"], "");
    assert!(unnamed["phone"].is_null());
    assert!(!jids_of(&all).contains(&"ghost@s.whatsapp.net".to_string()));
    assert!(
        !jids_of(&all).contains(&"me@s.whatsapp.net".to_string()),
        "outgoing sender_jid NULL must not list me"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn me_is_listed_from_a_self_chat_or_a_group_sender_row() {
    let (dir, index) = open_db(|conn| {
        insert_person(conn, "me@s.whatsapp.net", Some("Myself"), None);
        insert_chat(conn, 1, "me@s.whatsapp.net", "Notes to self", "direct");
        insert_chat(conn, 2, "group-family", "Family", "group");
        insert_message(conn, 1, 2, 1_700_000_000, false, Some("me@s.whatsapp.net"));
    });
    let server = server_at(dir.path(), &index, wide_limits(), "me", false);
    let (is_error, page, _) = list_contacts(&server, json!({})).await;
    assert!(!is_error, "{page}");
    let me = contact_by_jid(&page, "me@s.whatsapp.net");
    let chat_ids: Vec<i64> = me["chats"]
        .as_array()
        .expect("chats")
        .iter()
        .map(|chat| chat["id"].as_i64().expect("id"))
        .collect();
    assert_eq!(chat_ids, vec![2, 1]);
}

#[tokio::test(flavor = "current_thread")]
async fn contact_pages_follow_the_last_returned_key() {
    let (dir, index) = open_db(|conn| {
        for (index, name) in ["Cara", "Ana", "Bea"].iter().enumerate() {
            let jid = format!("p{index}@s.whatsapp.net");
            insert_person(conn, &jid, Some(name), None);
            insert_chat(
                conn,
                i64::try_from(index).expect("id") + 1,
                &jid,
                name,
                "direct",
            );
        }
    });
    let server = server_at(dir.path(), &index, wide_limits(), "pages", false);
    let (is_error, first, _) = list_contacts(&server, json!({"limit": 1})).await;
    assert!(!is_error, "{first}");
    assert_eq!(jids_of(&first), vec!["p1@s.whatsapp.net".to_string()]);
    assert_eq!(first["truncated"], false);
    let cursor = first["next_cursor"].as_str().expect("cursor");
    let key = cursor::parse_contact(cursor).expect("contact cursor");
    assert_eq!(key.name, "Ana");
    assert_eq!(key.jid, "p1@s.whatsapp.net");

    let (is_error, second, _) = list_contacts(&server, json!({"limit": 1, "cursor": cursor})).await;
    assert!(!is_error, "{second}");
    assert_eq!(jids_of(&second), vec!["p2@s.whatsapp.net".to_string()]);
    let cursor = second["next_cursor"].as_str().expect("cursor");
    let (is_error, third, _) = list_contacts(&server, json!({"limit": 1, "cursor": cursor})).await;
    assert!(!is_error, "{third}");
    assert_eq!(jids_of(&third), vec!["p0@s.whatsapp.net".to_string()]);
    assert!(third.get("next_cursor").is_none());
    assert_eq!(third["truncated"], false);
}

#[tokio::test(flavor = "current_thread")]
async fn literal_percent_and_underscore_filter_names() {
    let (dir, index) = open_db(|conn| {
        insert_person(conn, "pct@s.whatsapp.net", Some("100%_done"), None);
        insert_person(conn, "plain@s.whatsapp.net", Some("100Xdone"), None);
        insert_chat(conn, 1, "pct@s.whatsapp.net", "Pct", "direct");
        insert_chat(conn, 2, "plain@s.whatsapp.net", "Plain", "direct");
    });
    let server = server_at(dir.path(), &index, wide_limits(), "literal", false);
    let (is_error, matched, _) = list_contacts(&server, json!({"query": "%_"})).await;
    assert!(!is_error, "{matched}");
    assert_eq!(jids_of(&matched), vec!["pct@s.whatsapp.net".to_string()]);
    let (is_error, upper, _) = list_contacts(&server, json!({"query": "PCT"})).await;
    assert!(!is_error, "{upper}");
    assert_eq!(jids_of(&upper), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn char_cap_trims_contacts_and_the_cursor_resumes() {
    let (dir, index) = open_db(|conn| {
        for index in 0..4 {
            let jid = format!("c{index}@s.whatsapp.net");
            let name = format!("N{index}");
            insert_person(conn, &jid, Some(&name), None);
            insert_chat(conn, index + 1, &jid, &name, "direct");
        }
    });
    let wide = server_at(dir.path(), &index, wide_limits(), "wide", false);
    let (is_error, measured, length) = list_contacts(&wide, json!({"limit": 2})).await;
    assert!(!is_error, "{measured}");
    assert!(measured.get("next_cursor").is_some(), "{measured}");
    assert_eq!(measured["truncated"], false, "{measured}");
    let wide_count = jids_of(&measured).len();
    assert_eq!(wide_count, 2);

    let cap = length - 2;
    let tight = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: u32::try_from(cap).expect("cap"),
        },
        "tight",
        false,
    );
    let mut body = json!({"limit": 2});
    let mut seen = Vec::new();
    for _ in 0..8 {
        let (is_error, page, chars) = list_contacts(&tight, body.clone()).await;
        assert!(!is_error, "{page}");
        assert!(chars <= cap, "response is {chars}, cap is {cap}: {page}");
        seen.extend(jids_of(&page));
        let cursor = page.get("next_cursor").and_then(|value| value.as_str());
        if jids_of(&page).len() < 2 && cursor.is_some() {
            assert_eq!(page["truncated"], true, "{page}");
        }
        match cursor {
            Some(cursor) => body["cursor"] = json!(cursor),
            None => break,
        }
    }
    assert_eq!(
        seen,
        vec![
            "c0@s.whatsapp.net".to_string(),
            "c1@s.whatsapp.net".to_string(),
            "c2@s.whatsapp.net".to_string(),
            "c3@s.whatsapp.net".to_string(),
        ]
    );

    let tiny = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: 1,
        },
        "tiny",
        false,
    );
    let (is_error, skipped, _) = list_contacts(&tiny, json!({})).await;
    assert!(!is_error, "{skipped}");
    assert_eq!(jids_of(&skipped), Vec::<String>::new());
    assert_eq!(skipped["truncated"], true);
    let cursor = skipped["next_cursor"].as_str().expect("cursor").to_string();
    let key = cursor::parse_contact(&cursor).expect("contact cursor");
    assert_eq!(key.jid, "c0@s.whatsapp.net");
    let (is_error, rest, _) = list_contacts(&wide, json!({"cursor": cursor})).await;
    assert!(!is_error, "{rest}");
    assert_eq!(
        jids_of(&rest),
        vec![
            "c1@s.whatsapp.net".to_string(),
            "c2@s.whatsapp.net".to_string(),
            "c3@s.whatsapp.net".to_string(),
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn message_cap_marks_contact_pages_truncated() {
    let (dir, index) = open_db(|conn| {
        for index in 0..3 {
            let jid = format!("m{index}@s.whatsapp.net");
            insert_person(conn, &jid, Some(&jid), None);
            insert_chat(conn, index + 1, &jid, &jid, "direct");
        }
    });
    let server = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 1,
            max_chars_per_call: 40_000,
        },
        "cap",
        false,
    );
    let mut body = json!({"limit": 50});
    let mut seen = Vec::new();
    for _ in 0..8 {
        let (is_error, page, _) = list_contacts(&server, body.clone()).await;
        assert!(!is_error, "{page}");
        let count = jids_of(&page).len();
        seen.extend(jids_of(&page));
        match page.get("next_cursor").and_then(|value| value.as_str()) {
            Some(cursor) => {
                assert_eq!(count, 1, "{page}");
                assert_eq!(page["truncated"], true, "{page}");
                body["cursor"] = json!(cursor);
            }
            None => {
                assert_eq!(page["truncated"], false, "{page}");
                break;
            }
        }
    }
    assert_eq!(seen.len(), 3, "{seen:?}");
}

fn seed_pattern(conn: &Connection) {
    insert_chat(conn, 1, "ana@s.whatsapp.net", "Harbor", "direct");
    insert_person(conn, "ana@s.whatsapp.net", Some("Ana"), None);
    let t0 = 1_700_000_000;
    insert_message(conn, 1, 1, t0, true, None);
    insert_message(conn, 2, 1, t0 + 30, false, Some("ana@s.whatsapp.net"));
    insert_message(conn, 3, 1, t0 + 30 + GAP_6H, true, None);
    insert_message(
        conn,
        4,
        1,
        t0 + 30 + GAP_6H + GAP_6H + 1,
        false,
        Some("ana@s.whatsapp.net"),
    );
}

fn pattern_times() -> [i64; 4] {
    let t0 = 1_700_000_000;
    [t0, t0 + 30, t0 + 30 + GAP_6H, t0 + 30 + GAP_6H + GAP_6H + 1]
}

#[tokio::test(flavor = "current_thread")]
async fn get_stats_matches_hand_counts_in_local_time() {
    let (dir, index) = open_db(seed_pattern);
    let server = server_at(dir.path(), &index, wide_limits(), "stats", false);
    let (is_error, stats, _) = get_stats(&server, json!({})).await;
    assert!(!is_error, "{stats}");
    assert_eq!(stats["truncated"], false);
    assert!(stats.get("groups").is_none(), "{stats}");
    assert!(stats.get("next_cursor").is_none(), "{stats}");
    assert_eq!(stats["counts"]["in"], 2);
    assert_eq!(stats["counts"]["out"], 2);
    assert_eq!(stats["counts"]["total"], 4);
    assert_eq!(stats["reply_time"]["samples"], 2);
    let gaps = [30_i64, GAP_6H + 1];
    let mut ordered = gaps;
    ordered.sort_unstable();
    let span = ordered[1] - ordered[0];
    let median = ordered[0] + span / 2 + span % 2;
    assert_eq!(stats["reply_time"]["median_seconds"], median);
    assert_eq!(stats["starters"]["mine"], 1);
    assert_eq!(stats["starters"]["theirs"], 1);
    assert_eq!(stats["starters"]["ratio_mine"], 0.5);

    let mut hours = vec![0; 24];
    let mut weekdays = vec![0; 7];
    let mut months: Vec<(String, i64, i64)> = Vec::new();
    for (index, ts) in pattern_times().into_iter().enumerate() {
        let (hour, weekday, month) = local_bucket(ts);
        hours[hour] += 1;
        weekdays[weekday] += 1;
        let outgoing = index % 2 == 0;
        match months.iter_mut().find(|(label, _, _)| label == &month) {
            Some((_, incoming, outgoing_count)) => {
                if outgoing {
                    *outgoing_count += 1;
                } else {
                    *incoming += 1;
                }
            }
            None => months.push((month, i64::from(!outgoing), i64::from(outgoing))),
        }
    }
    months.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    assert_eq!(stats["by_hour"], json!(hours));
    assert_eq!(stats["by_weekday"], json!(weekdays));
    let got_months = stats["by_month"].as_array().expect("months");
    assert_eq!(got_months.len(), months.len());
    for (got, (month, incoming, outgoing)) in got_months.iter().zip(months) {
        assert_eq!(got["month"], month);
        assert_eq!(got["in"], incoming);
        assert_eq!(got["out"], outgoing);
    }
    assert_no_message_text(&stats);

    let (is_error, counts_only, _) = get_stats(&server, json!({"metrics": ["counts"]})).await;
    assert!(!is_error, "{counts_only}");
    assert!(counts_only.get("by_hour").is_none(), "{counts_only}");
    assert!(counts_only.get("starters").is_none(), "{counts_only}");
    assert_eq!(counts_only["counts"]["total"], 4);

    let after = to_iso(pattern_times()[2]).expect("after");
    let before = to_iso(pattern_times()[3]).expect("before");
    let (is_error, ranged, _) = get_stats(
        &server,
        json!({"metrics": ["counts"], "after": after, "before": before}),
    )
    .await;
    assert!(!is_error, "{ranged}");
    assert_eq!(ranged["counts"]["total"], 1);
    assert_eq!(ranged["counts"]["out"], 1);
}

fn seed_groups(conn: &Connection) {
    insert_chat(conn, 1, "zebra@s.whatsapp.net", "Zebra", "direct");
    insert_chat(conn, 2, "alpha@s.whatsapp.net", "Alpha", "direct");
    insert_chat(conn, 3, "group-mid", "Mid", "group");
    insert_person(conn, "b@s.whatsapp.net", Some("Zed"), None);
    insert_person(conn, "a@s.whatsapp.net", Some("Amy"), None);
    insert_person(conn, "noname@s.whatsapp.net", None, None);
    insert_message(conn, 1, 1, 1_700_000_000, true, None);
    insert_message(conn, 2, 2, 1_700_000_100, true, None);
    insert_message(conn, 3, 3, 1_700_000_200, false, Some("b@s.whatsapp.net"));
    insert_message(conn, 4, 3, 1_700_000_300, false, Some("a@s.whatsapp.net"));
    insert_message(
        conn,
        5,
        3,
        1_700_000_400,
        false,
        Some("noname@s.whatsapp.net"),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn grouped_stats_rank_by_total_then_id_or_jid() {
    let (dir, index) = open_db(seed_groups);
    let server = server_at(dir.path(), &index, wide_limits(), "groups", false);
    let (is_error, chats, _) = get_stats(
        &server,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{chats}");
    assert_eq!(chats["truncated"], false);
    assert!(chats.get("counts").is_none(), "{chats}");
    assert!(chats.get("next_cursor").is_none(), "{chats}");
    assert_eq!(group_ids(&chats), vec![3, 1, 2]);
    assert_eq!(chats["groups"][0]["counts"]["total"], 3);
    assert_eq!(chats["groups"][1]["key"]["chat"]["name"], "Zebra");
    assert_eq!(chats["groups"][2]["key"]["chat"]["name"], "Alpha");
    insta::assert_json_snapshot!("stats_grouped_chats", chats);

    let (is_error, top, _) = get_stats(
        &server,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 1}),
    )
    .await;
    assert!(!is_error, "{top}");
    assert_eq!(group_ids(&top), vec![3]);
    assert_eq!(top["truncated"], false);

    let (is_error, people, _) = get_stats(
        &server,
        json!({"group_by": "contact", "metrics": ["counts"]}),
    )
    .await;
    assert!(!is_error, "{people}");
    assert_eq!(
        group_jids(&people),
        vec![
            "a@s.whatsapp.net".to_string(),
            "alpha@s.whatsapp.net".to_string(),
            "b@s.whatsapp.net".to_string(),
            "noname@s.whatsapp.net".to_string(),
            "zebra@s.whatsapp.net".to_string(),
        ]
    );
    let unnamed = people["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .find(|group| group["key"]["contact"]["jid"] == "noname@s.whatsapp.net")
        .expect("unnamed");
    assert_eq!(unnamed["key"]["contact"]["name"], "");
    assert_eq!(unnamed["counts"]["in"], 1);

    let amy = people["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .find(|group| group["key"]["contact"]["jid"] == "a@s.whatsapp.net")
        .expect("amy");
    assert_eq!(amy["counts"]["total"], 1);
    assert_eq!(amy["counts"]["in"], 1);
    assert_eq!(amy["counts"]["out"], 0);

    let (is_error, scoped, _) = get_stats(
        &server,
        json!({
            "group_by": "contact",
            "metrics": ["counts"],
            "scope": {"chat": "Mid", "contact": "a@s.whatsapp.net"}
        }),
    )
    .await;
    assert!(!is_error, "{scoped}");
    assert_eq!(group_jids(&scoped), vec!["a@s.whatsapp.net".to_string()]);
    assert_eq!(scoped["groups"][0]["counts"]["total"], 1);
    assert_eq!(scoped["groups"][0]["counts"]["in"], 1);
}

#[tokio::test(flavor = "current_thread")]
async fn grouped_stats_trim_to_the_character_cap_without_a_cursor() {
    let (dir, index) = open_db(|conn| {
        for id in 1..=4 {
            let name = format!("Chat{id:02}-{}", "n".repeat(80));
            insert_chat(conn, id, &format!("c{id}@s.whatsapp.net"), &name, "direct");
            for offset in 0..id {
                insert_message(
                    conn,
                    id * 10 + offset,
                    id,
                    1_700_000_000 + offset,
                    true,
                    None,
                );
            }
        }
    });
    let wide = server_at(dir.path(), &index, wide_limits(), "wide", false);
    let (is_error, full, length) = get_stats(
        &wide,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{full}");
    let full_ids = group_ids(&full);
    assert_eq!(full_ids, vec![4, 3, 2, 1], "{full}");
    assert_eq!(full["truncated"], false);
    assert!(length > 4, "{length}");

    let cap = length - 2;
    let tight = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: u32::try_from(cap).expect("cap"),
        },
        "tight",
        false,
    );
    let (is_error, trimmed, chars) = get_stats(
        &tight,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{trimmed}");
    assert!(chars <= cap, "response is {chars}, cap is {cap}: {trimmed}");
    assert_eq!(trimmed["truncated"], true, "{trimmed}");
    assert!(trimmed.get("next_cursor").is_none(), "{trimmed}");
    let kept = group_ids(&trimmed);
    assert!(!kept.is_empty(), "{trimmed}");
    assert!(kept.len() < full_ids.len(), "{trimmed}");
    assert_eq!(kept, full_ids[..kept.len()]);
    assert_no_message_text(&trimmed);

    let blocked = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: 40,
        },
        "blocked",
        false,
    );
    let (is_error, empty, chars) = get_stats(
        &blocked,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{empty}");
    assert!(chars <= 40, "{chars} {empty}");
    assert_eq!(empty["truncated"], true, "{empty}");
    assert_eq!(empty["groups"].as_array().map(Vec::len), Some(0));
    assert!(empty.get("next_cursor").is_none(), "{empty}");

    let capped = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 2,
            max_chars_per_call: 40_000,
        },
        "items",
        false,
    );
    let (is_error, two, _) = get_stats(
        &capped,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{two}");
    assert_eq!(group_ids(&two), vec![4, 3]);
    assert_eq!(two["truncated"], true, "{two}");
    assert!(two.get("next_cursor").is_none(), "{two}");
}

#[tokio::test(flavor = "current_thread")]
async fn summary_trims_when_the_character_cap_is_below_the_full_object() {
    let (dir, index) = open_db(|conn| {
        insert_chat(conn, 1, "ana@s.whatsapp.net", "Harbor", "direct");
        insert_message(conn, 1, 1, 1_700_000_000, true, None);
    });
    let wide = server_at(dir.path(), &index, wide_limits(), "wide", false);
    let (is_error, full, length) = get_stats(&wide, json!({})).await;
    assert!(!is_error, "{full}");
    assert_eq!(full["truncated"], false);
    assert!(full.get("counts").is_some());
    let cap = length - 2;
    let tight = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: u32::try_from(cap).expect("cap"),
        },
        "tight",
        false,
    );
    let (is_error, trimmed, chars) = get_stats(&tight, json!({})).await;
    assert!(!is_error, "{trimmed}");
    assert!(chars <= cap, "{chars} > {cap}: {trimmed}");
    assert_eq!(trimmed["truncated"], true, "{trimmed}");
    assert!(trimmed.get("groups").is_none(), "{trimmed}");
    assert!(trimmed.get("next_cursor").is_none(), "{trimmed}");
    let full_keys = full.as_object().expect("object").len();
    let kept_keys = trimmed.as_object().expect("object").len();
    assert!(kept_keys < full_keys, "{trimmed}");
}

#[tokio::test(flavor = "current_thread")]
async fn errors_name_the_fix_and_hide_the_index_path() {
    let (dir, index) = open_db(seed_pattern);
    let server = server_at(dir.path(), &index, wide_limits(), "errors", false);
    let missing_path = index.with_file_name("missing.db");
    let missing = Server::new(
        missing_path.clone(),
        wide_limits(),
        File::create(dir.path().join("audit-missing.jsonl")).expect("audit"),
        false,
    );
    let text = error_text(
        &missing
            .list_contacts(Parameters(
                serde_json::from_value(json!({})).expect("params"),
            ))
            .await,
    );
    assert_eq!(text, "The index has not been built yet. Run: wa-mcp sync");
    assert!(!text.contains(&missing_path.display().to_string()));

    let text = error_text(
        &server
            .list_contacts(Parameters(
                serde_json::from_value(json!({"cursor": "nope"})).expect("params"),
            ))
            .await,
    );
    assert_eq!(
        text,
        "Cursor is not valid for this query. Repeat the call without cursor."
    );

    let text = error_text(
        &server
            .get_stats(Parameters(
                serde_json::from_value(json!({"after": "yesterday"})).expect("params"),
            ))
            .await,
    );
    assert_eq!(
        text,
        "after must be YYYY-MM-DD or an ISO 8601 timestamp with a numeric offset."
    );
    assert!(!text.contains(&index.display().to_string()));

    let (dir, index) = open_db(|conn| {
        insert_chat(conn, 1, "ana@s.whatsapp.net", "Ana Gómez", "direct");
        insert_chat(conn, 2, "anabel@s.whatsapp.net", "Anabel Ruiz", "direct");
        insert_message(conn, 1, 1, 1_700_000_000, true, None);
    });
    let server = server_at(dir.path(), &index, wide_limits(), "ambiguous", false);
    let text = error_text(
        &server
            .get_stats(Parameters(
                serde_json::from_value(json!({"scope": {"chat": "Ana"}})).expect("params"),
            ))
            .await,
    );
    assert_eq!(
        text,
        "No chat matches 'Ana'. Candidates: Ana Gómez, Anabel Ruiz. Use list_chats to browse."
    );
}

#[tokio::test(flavor = "current_thread")]
async fn audit_records_the_call_and_not_the_result_names() {
    let (dir, index) = open_db(seed_contacts);
    let audit = dir.path().join("audit-contacts.jsonl");
    let file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(&audit)
        .expect("audit");
    let server = Server::new(index, wide_limits(), file, false);
    let _ = list_contacts(&server, json!({"query": "góm"})).await;
    let _ = get_stats(
        &server,
        json!({"group_by": "chat", "metrics": ["counts"], "scope": {"chat": 1}}),
    )
    .await;
    let raw = std::fs::read_to_string(&audit).expect("audit");
    assert!(!raw.contains(BODY), "{raw}");
    assert!(!raw.contains("Beatriz"), "{raw}");
    assert!(!raw.contains("Neighbors"), "{raw}");
    assert!(!raw.contains("Ghost"), "{raw}");
    let lines: Vec<Value> = raw
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("audit json"))
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["tool"], "list_contacts");
    assert_eq!(lines[0]["args"]["query"], "góm");
    assert_eq!(lines[0]["count"], 1);
    assert!(lines[0]["ts"].as_str().is_some());
    assert_eq!(lines[1]["tool"], "get_stats");
    assert_eq!(lines[1]["args"]["scope"]["chat"], 1);
    assert_eq!(lines[1]["count"], 1);

    let hashed_audit = dir.path().join("audit-hashed.jsonl");
    let hashed = Server::new(
        dir.path().join("index.db"),
        wide_limits(),
        File::options()
            .create(true)
            .append(true)
            .read(true)
            .open(&hashed_audit)
            .expect("audit"),
        true,
    );
    let _ = list_contacts(&hashed, json!({"query": "góm"})).await;
    let raw = std::fs::read_to_string(&hashed_audit).expect("audit");
    assert!(!raw.contains("góm"), "{raw}");
    let lines: Vec<Value> = raw
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("audit json"))
        .collect();
    let query = lines[0]["args"]["query"].as_str().expect("query");
    assert_eq!(query.len(), 64);
    assert!(query.chars().all(|ch| ch.is_ascii_hexdigit()));
}

fn audit_lines(path: &Path) -> Vec<Value> {
    let raw = std::fs::read_to_string(path).expect("audit");
    assert!(!raw.contains(BODY), "{raw}");
    raw.lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("audit json"))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn failed_calls_audit_one_line_with_count_zero() {
    let (dir, index) = open_db(seed_pattern);
    let audit = dir.path().join("audit-errors.jsonl");
    let server = Server::new(
        index.clone(),
        wide_limits(),
        File::options()
            .create(true)
            .append(true)
            .read(true)
            .open(&audit)
            .expect("audit"),
        false,
    );
    let calls = [
        ("list_contacts", json!({"cursor": "nope"})),
        ("get_stats", json!({"after": "yesterday"})),
        ("get_stats", json!({"scope": {"chat": "Missing Chat"}})),
    ];
    for (tool, body) in calls {
        let text = match tool {
            "list_contacts" => error_text(
                &server
                    .list_contacts(Parameters(serde_json::from_value(body).expect("params")))
                    .await,
            ),
            "get_stats" => error_text(
                &server
                    .get_stats(Parameters(serde_json::from_value(body).expect("params")))
                    .await,
            ),
            _ => unreachable!(),
        };
        assert!(!text.contains(BODY), "{text}");
        assert!(!text.contains(&index.display().to_string()), "{text}");
    }
    let lines = audit_lines(&audit);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0]["tool"], "list_contacts");
    assert_eq!(lines[0]["count"], 0);
    assert_eq!(lines[0]["args"]["cursor"], "nope");
    assert_eq!(lines[1]["tool"], "get_stats");
    assert_eq!(lines[1]["count"], 0);
    assert_eq!(lines[1]["args"]["after"], "yesterday");
    assert_eq!(lines[2]["tool"], "get_stats");
    assert_eq!(lines[2]["count"], 0);
    assert_eq!(lines[2]["args"]["scope"]["chat"], "Missing Chat");
    for line in &lines {
        assert!(line["args"].is_object(), "{line}");
        assert!(line["ts"].as_str().is_some(), "{line}");
    }

    for tool in ["list_contacts", "get_stats"] {
        let missing_audit = dir.path().join(format!("audit-missing-{tool}.jsonl"));
        let missing = Server::new(
            index.with_file_name(format!("missing-{tool}.db")),
            wide_limits(),
            File::create(&missing_audit).expect("audit"),
            false,
        );
        let text = match tool {
            "list_contacts" => error_text(
                &missing
                    .list_contacts(Parameters(
                        serde_json::from_value(json!({})).expect("params"),
                    ))
                    .await,
            ),
            "get_stats" => error_text(
                &missing
                    .get_stats(Parameters(
                        serde_json::from_value(json!({})).expect("params"),
                    ))
                    .await,
            ),
            _ => unreachable!(),
        };
        assert_eq!(text, "The index has not been built yet. Run: wa-mcp sync");
        let lines = audit_lines(&missing_audit);
        assert_eq!(lines.len(), 1, "{tool} {lines:?}");
        assert_eq!(lines[0]["tool"], tool);
        assert_eq!(lines[0]["count"], 0);
        assert!(lines[0]["args"].is_object(), "{lines:?}");
    }
}

fn last_contact_key(page: &Value) -> (String, String) {
    let items = page["items"].as_array().expect("items");
    let last = items.last().expect("item");
    (
        last["name"].as_str().expect("name").to_string(),
        last["jid"].as_str().expect("jid").to_string(),
    )
}

fn assert_cursor_is_last(page: &Value) {
    let cursor = page["next_cursor"].as_str().expect("cursor");
    let key = cursor::parse_contact(cursor).expect("contact cursor");
    let items = page["items"].as_array().expect("items");
    assert!(items.len() >= 2, "cursor page has one item: {page}");
    let (name, jid) = last_contact_key(page);
    assert_eq!(key.name, name, "{page}");
    assert_eq!(key.jid, jid, "{page}");
    let first = items.first().expect("first");
    assert_ne!(key.jid, first["jid"].as_str().unwrap_or(""), "{page}");
}

#[tokio::test(flavor = "current_thread")]
async fn multi_item_pages_cursor_the_last_contact() {
    let (dir, index) = open_db(|conn| {
        for index in 0..6 {
            let jid = format!("p{index}@s.whatsapp.net");
            let name = format!("N{index}-{}", "x".repeat(40));
            insert_person(conn, &jid, Some(&name), None);
            insert_chat(conn, index + 1, &jid, &name, "direct");
        }
    });
    let expected: Vec<String> = (0..6)
        .map(|index| format!("p{index}@s.whatsapp.net"))
        .collect();
    let wide = server_at(dir.path(), &index, wide_limits(), "wide", false);
    let mut body = json!({"limit": 3});
    let mut seen = Vec::new();
    for _ in 0..4 {
        let (is_error, page, _) = list_contacts(&wide, body.clone()).await;
        assert!(!is_error, "{page}");
        assert_eq!(page["truncated"], false, "{page}");
        seen.extend(jids_of(&page));
        match page.get("next_cursor").and_then(|value| value.as_str()) {
            Some(_) => {
                assert_eq!(jids_of(&page).len(), 3, "{page}");
                assert_cursor_is_last(&page);
                body["cursor"] = page["next_cursor"].clone();
            }
            None => break,
        }
    }
    assert_eq!(seen, expected);

    let (is_error, measured, length) = list_contacts(&wide, json!({"limit": 2})).await;
    assert!(!is_error, "{measured}");
    assert_eq!(jids_of(&measured).len(), 2, "{measured}");
    let tight = server_at(
        dir.path(),
        &index,
        Limits {
            max_messages_per_call: 200,
            max_chars_per_call: u32::try_from(length).expect("cap"),
        },
        "tight",
        false,
    );
    let mut body = json!({"limit": 6});
    let mut seen = Vec::new();
    for _ in 0..8 {
        let (is_error, page, chars) = list_contacts(&tight, body.clone()).await;
        assert!(!is_error, "{page}");
        assert!(chars <= length, "{chars} > {length}: {page}");
        let count = jids_of(&page).len();
        seen.extend(jids_of(&page));
        match page.get("next_cursor").and_then(|value| value.as_str()) {
            Some(_) => {
                assert_eq!(count, 2, "{page}");
                assert_eq!(page["truncated"], true, "{page}");
                assert_cursor_is_last(&page);
                body["cursor"] = page["next_cursor"].clone();
            }
            None => break,
        }
    }
    assert_eq!(seen, expected);
}

#[tokio::test(flavor = "current_thread")]
async fn grouped_stats_fit_each_cap_just_under_the_full_json() {
    let (dir, index) = open_db(|conn| {
        for id in 1..=4 {
            let name = format!("Chat{id}");
            insert_chat(conn, id, &format!("c{id}@s.whatsapp.net"), &name, "direct");
            for offset in 0..id {
                insert_message(
                    conn,
                    id * 10 + offset,
                    id,
                    1_700_000_000 + offset,
                    true,
                    None,
                );
            }
        }
    });
    let wide = server_at(dir.path(), &index, wide_limits(), "wide", false);
    let (is_error, full, length) = get_stats(
        &wide,
        json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
    )
    .await;
    assert!(!is_error, "{full}");
    let full_ids = group_ids(&full);
    assert!(full_ids.len() >= 2, "{full}");
    assert_eq!(full["truncated"], false, "{full}");
    assert!(length > 5, "{length}");
    for slack in 1..=5 {
        let cap = length - slack;
        let tight = server_at(
            dir.path(),
            &index,
            Limits {
                max_messages_per_call: 200,
                max_chars_per_call: u32::try_from(cap).expect("cap"),
            },
            &format!("slack-{slack}"),
            false,
        );
        let (is_error, stats, chars) = get_stats(
            &tight,
            json!({"group_by": "chat", "metrics": ["counts"], "top": 10}),
        )
        .await;
        assert!(!is_error, "{stats}");
        assert!(
            chars <= cap,
            "slack {slack}: response is {chars}, cap is {cap}: {stats}"
        );
        let kept = group_ids(&stats);
        assert_eq!(&full_ids[..kept.len()], kept.as_slice(), "{stats}");
        if kept.len() < full_ids.len() {
            assert_eq!(stats["truncated"], true, "slack {slack}: {stats}");
        }
        assert!(stats.get("next_cursor").is_none(), "{stats}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_shorter_starter_gap_counts_a_five_hour_gap() {
    let (dir, index) = open_db(|conn| {
        insert_chat(conn, 1, "ana@s.whatsapp.net", "Harbor", "direct");
        let t0 = 1_700_000_000;
        insert_message(conn, 1, 1, t0, true, None);
        insert_message(conn, 2, 1, t0 + 5 * 3600, true, None);
    });
    let default = server_at(dir.path(), &index, wide_limits(), "default", false);
    let (is_error, stats, _) = get_stats(&default, json!({"metrics": ["starters"]})).await;
    assert!(!is_error, "{stats}");
    assert_eq!(stats["starters"]["mine"], 1, "{stats}");

    let audit = dir.path().join("audit-gap.jsonl");
    let shorter = Server::new(
        index,
        wide_limits(),
        File::create(&audit).expect("audit"),
        false,
    )
    .with_starter_gap_hours(4);
    let (is_error, stats, _) = get_stats(&shorter, json!({"metrics": ["starters"]})).await;
    assert!(!is_error, "{stats}");
    assert_eq!(stats["starters"]["mine"], 2, "{stats}");
    assert_eq!(stats["starters"]["theirs"], 0, "{stats}");
}

fn contact_name() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just(".".to_string()),
        Just("%".to_string()),
        Just("%2E".to_string()),
        Just("a.b".to_string()),
        Just(" ".to_string()),
        Just("é".to_string()),
        Just("É".to_string()),
        Just("A".to_string()),
        Just("a".to_string()),
        Just("B".to_string()),
        "[ -~]{0,20}",
    ]
}

fn optional_phone() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some(String::new())),
        "[0-9]{1,12}".prop_map(Some),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 40,
        ..ProptestConfig::default()
    })]

    #[test]
    fn paging_lists_each_direct_contact_once_in_name_then_jid_order(
        people in prop::collection::vec((contact_name(), optional_phone()), 1..=8),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let (dir, index) = open_db(|conn| {
                for (index, (name, phone)) in people.iter().enumerate() {
                    let jid = format!("{index:02}@s.whatsapp.net");
                    insert_person(conn, &jid, Some(name.as_str()), phone.as_deref());
                    let id = i64::try_from(index).expect("id") + 1;
                    insert_chat(conn, id, &jid, &format!("chat-{jid}"), "direct");
                }
            });
            let server = server_at(dir.path(), &index, wide_limits(), "prop", false);
            let mut expected: Vec<(String, String, Option<String>)> = people
                .iter()
                .enumerate()
                .map(|(index, (name, phone))| {
                    (
                        name.clone(),
                        format!("{index:02}@s.whatsapp.net"),
                        phone.clone(),
                    )
                })
                .collect();
            expected.sort_by(|left, right| {
                left.0
                    .as_bytes()
                    .cmp(right.0.as_bytes())
                    .then_with(|| left.1.as_bytes().cmp(right.1.as_bytes()))
            });

            let mut seen = Vec::new();
            let mut body = json!({"limit": 1});
            for _ in 0..16 {
                let (is_error, page, _) = list_contacts(&server, body.clone()).await;
                assert!(!is_error, "{page}");
                let items = page["items"].as_array().expect("items");
                assert!(items.len() <= 1, "{page}");
                if let Some(item) = items.first() {
                    seen.push((
                        item["name"].as_str().expect("name").to_string(),
                        item["jid"].as_str().expect("jid").to_string(),
                        item["phone"].as_str().map(str::to_string),
                    ));
                    let chats = item["chats"].as_array().expect("chats");
                    assert_eq!(chats.len(), 1, "{item}");
                }
                match page.get("next_cursor").and_then(|value| value.as_str()) {
                    Some(cursor) => {
                        assert_eq!(items.len(), 1, "{page}");
                        assert_eq!(page["truncated"], false, "{page}");
                        let key = cursor::parse_contact(cursor).expect("cursor");
                        let last = items.first().expect("item");
                        assert_eq!(key.name, last["name"].as_str().unwrap_or(""));
                        assert_eq!(key.jid, last["jid"].as_str().unwrap_or(""));
                        body["cursor"] = json!(cursor);
                    }
                    None => break,
                }
            }
            assert_eq!(seen, expected);
        });
    }
}
