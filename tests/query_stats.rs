//! `get_stats` over the index (FR-021).
//!
//! Counts, reply gaps, and starters below are hand-counted. Hour, weekday, and
//! month buckets are derived from each timestamp's local offset, not from the
//! SQL under test. These tests do not change `TZ`.

use std::collections::BTreeMap;

use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime, Time, UtcOffset};
use wa_mcp::index::chatref::{self, ChatRef};
use wa_mcp::index::open_writer;
use wa_mcp::index::query::stats::{
    Counts, Error, Group, GroupBy, GroupKey, Metric, MonthCount, Query, ReplyTime, Starters, Stats,
    Summary, compute,
};

const T0: i64 = 1_700_000_000;
const REPLY_MIN: i64 = 10;
const REPLY_MAX: i64 = 24 * 3600;

fn open_index() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_writer(&dir.path().join("index.db")).expect("index");
    (dir, conn)
}

fn insert_chat(conn: &Connection, id: i64, jid: &str, name: &str, kind: &str, archived: bool) {
    conn.execute(
        "INSERT INTO chat (id, jid, name, kind, archived, msg_count) \
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        (id, jid, name, kind, i64::from(archived)),
    )
    .expect("insert chat");
}

fn insert_person(conn: &Connection, jid: &str, name: Option<&str>) {
    conn.execute(
        "INSERT INTO person (jid, name, is_me) VALUES (?1, ?2, 0)",
        (jid, name),
    )
    .expect("insert person");
}

fn insert_message(
    conn: &Connection,
    id: i64,
    chat_id: i64,
    ts: i64,
    outgoing: bool,
    sender: Option<&str>,
    deleted: bool,
) {
    conn.execute(
        "INSERT INTO message \
         (id, chat_id, ts, sender_jid, outgoing, kind, text, deleted) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'text', NULL, ?6)",
        (
            id,
            chat_id,
            ts,
            sender,
            i64::from(outgoing),
            i64::from(deleted),
        ),
    )
    .expect("insert message");
}

fn query(gap_hours: u32) -> Query<'static> {
    Query {
        chat: None,
        contact: None,
        after: None,
        before: None,
        metrics: None,
        group_by: None,
        top: None,
        starter_gap_hours: gap_hours,
    }
}

fn summary_of(stats: Stats) -> Summary {
    match stats {
        Stats::Summary(summary) => *summary,
        Stats::Groups(_) => panic!("expected an ungrouped summary"),
    }
}

fn groups_of(stats: Stats) -> Vec<Group> {
    match stats {
        Stats::Groups(groups) => groups,
        Stats::Summary(_) => panic!("expected groups"),
    }
}

fn counts_of(summary: &Summary) -> &Counts {
    summary.counts.as_ref().expect("counts")
}

fn reply_of(summary: &Summary) -> &ReplyTime {
    summary.reply_time.as_ref().expect("reply time")
}

fn starters_of(summary: &Summary) -> &Starters {
    summary.starters.as_ref().expect("starters")
}

fn chat_id(key: &GroupKey) -> i64 {
    match key {
        GroupKey::Chat { id, .. } => *id,
        GroupKey::Contact { .. } => panic!("expected a chat group"),
    }
}

fn contact_jid(key: &GroupKey) -> &str {
    match key {
        GroupKey::Contact { jid, .. } => jid.as_str(),
        GroupKey::Chat { .. } => panic!("expected a contact group"),
    }
}

/// Local hour (0–23), Monday-first weekday (Monday = 0), and `YYYY-MM`.
fn local_bucket(ts: i64) -> (usize, usize, String) {
    let utc = OffsetDateTime::from_unix_timestamp(ts).expect("timestamp");
    let offset = UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC);
    let local = utc.checked_to_offset(offset).expect("local civil time");
    let month = format!("{:04}-{:02}", local.year(), local.month() as u8);
    (
        usize::from(local.hour()),
        usize::from(local.weekday().number_days_from_monday()),
        month,
    )
}

fn buckets_from(rows: &[(i64, bool)]) -> ([i64; 24], [i64; 7], Vec<MonthCount>) {
    let mut hours = [0; 24];
    let mut weekdays = [0; 7];
    let mut months: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for &(ts, outgoing) in rows {
        let (hour, weekday, month) = local_bucket(ts);
        hours[hour] += 1;
        weekdays[weekday] += 1;
        let entry = months.entry(month).or_insert((0, 0));
        if outgoing {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
    }
    let months = months
        .into_iter()
        .map(|(month, (incoming, outgoing))| MonthCount {
            month,
            incoming,
            outgoing,
        })
        .collect();
    (hours, weekdays, months)
}

/// Median of reply gaps. Even counts take the mean of the two middle values,
/// rounded half up (gaps are non-negative).
fn median_gap(gaps: &[i64]) -> Option<i64> {
    let mut ordered = gaps.to_vec();
    ordered.sort_unstable();
    let count = ordered.len();
    if count == 0 {
        return None;
    }
    if count % 2 == 1 {
        return Some(ordered[count / 2]);
    }
    let lower = ordered[count / 2 - 1];
    let upper = ordered[count / 2];
    let span = upper - lower;
    Some(lower + span / 2 + span % 2)
}

/// Counts, samples, median, and starters are literals. Buckets come from
/// `local_bucket`, which does not read the SQL under test.
fn hand_summary(
    incoming: i64,
    outgoing: i64,
    timed: &[(i64, bool)],
    gaps: &[i64],
    median: Option<i64>,
    mine: i64,
    theirs: i64,
) -> Summary {
    assert_eq!(median_gap(gaps), median);
    let (by_hour, by_weekday, by_month) = buckets_from(timed);
    let starters = mine + theirs;
    Summary {
        counts: Some(Counts {
            incoming,
            outgoing,
            total: incoming + outgoing,
        }),
        by_hour: Some(by_hour),
        by_weekday: Some(by_weekday),
        by_month: Some(by_month),
        reply_time: Some(ReplyTime {
            median_seconds: median,
            samples: i64::try_from(gaps.len()).expect("samples"),
        }),
        starters: Some(Starters {
            mine,
            theirs,
            ratio_mine: (starters > 0).then_some(mine as f64 / starters as f64),
        }),
    }
}

#[test]
fn direct_chat_counts_replies_starters_and_local_buckets() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "ana@x", "Ana", "direct", true);
    // Archived and deleted rows still count: nothing in FR-021 drops them.
    let rows = [
        (1, T0, true, false),
        (2, T0 + 9, false, false),
        (3, T0 + 19, true, false),
        (4, T0 + 29, false, false),
        (5, T0 + 29 + REPLY_MAX, true, false),
        (6, T0 + 29 + 2 * REPLY_MAX, false, false),
        (7, T0 + 29 + 2 * REPLY_MAX + REPLY_MAX + 1, false, false),
        (8, T0 + 40 * 86_400, true, true),
    ];
    for (id, ts, outgoing, deleted) in rows {
        let sender = if outgoing { None } else { Some("ana@x") };
        insert_message(&conn, id, 1, ts, outgoing, sender, deleted);
    }

    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let counts = counts_of(&summary);
    assert_eq!(counts.incoming, 4);
    assert_eq!(counts.outgoing, 4);
    assert_eq!(counts.total, 8);
    let reply = reply_of(&summary);
    // Gaps 10 and 86400. 9 is too short; 86401 follows an incoming message.
    assert_eq!(reply.samples, 2);
    assert_eq!(reply.median_seconds, Some(43_205));
    let starters = starters_of(&summary);
    // First message, the 24h gap, the 86401 gap, and the 40-day gap.
    assert_eq!(starters.mine, 3);
    assert_eq!(starters.theirs, 2);
    assert_eq!(starters.ratio_mine, Some(3.0 / 5.0));

    let timed: Vec<(i64, bool)> = rows
        .iter()
        .map(|(_, ts, outgoing, _)| (*ts, *outgoing))
        .collect();
    let (hours, weekdays, months) = buckets_from(&timed);
    assert_eq!(summary.by_hour.expect("hours"), hours);
    assert_eq!(summary.by_weekday.expect("weekdays"), weekdays);
    assert_eq!(summary.by_month.expect("months"), months);
    assert!(months.len() >= 2, "40 days span two local months");
    assert_eq!(hours.iter().sum::<i64>(), 8);
    assert_eq!(weekdays.iter().sum::<i64>(), 8);
}

#[test]
fn even_median_rounds_half_up() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    // id 2 and id 3 share a timestamp; the lower id is earlier.
    insert_message(&conn, 1, 1, 0, true, None, false);
    insert_message(&conn, 2, 1, 10, false, Some("a@x"), false);
    insert_message(&conn, 3, 1, 10, true, None, false);
    insert_message(&conn, 4, 1, 21, false, Some("a@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let reply = reply_of(&summary);
    assert_eq!(reply.samples, 2);
    assert_eq!(reply.median_seconds, median_gap(&[10, 11]));
    assert_eq!(reply.median_seconds, Some(11));
}

#[test]
fn odd_median_is_the_middle_sample() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    let rows = [
        (1, 0, true),
        (2, 10, false),
        (3, 100, true),
        (4, 120, false),
        (5, 200, true),
        (6, 230, false),
    ];
    for (id, ts, outgoing) in rows {
        let sender = if outgoing { None } else { Some("a@x") };
        insert_message(&conn, id, 1, ts, outgoing, sender, false);
    }
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let reply = reply_of(&summary);
    assert_eq!(reply.samples, 3);
    assert_eq!(reply.median_seconds, Some(20));
}

#[test]
fn range_is_half_open_and_keeps_the_previous_message_for_lag() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_message(&conn, 1, 1, 100, true, None, false);
    insert_message(&conn, 2, 1, 200, false, Some("a@x"), false);
    insert_message(&conn, 3, 1, 300, true, None, false);

    let inside = summary_of(
        compute(
            &conn,
            &Query {
                after: Some(200),
                before: Some(300),
                ..query(6)
            },
        )
        .expect("range"),
    );
    assert_eq!(counts_of(&inside).incoming, 1);
    assert_eq!(counts_of(&inside).outgoing, 0);
    // The outgoing prompt at t=100 is outside the range and still opens the reply.
    assert_eq!(reply_of(&inside).samples, 1);
    assert_eq!(reply_of(&inside).median_seconds, Some(100));
    assert_eq!(starters_of(&inside).mine, 0);
    assert_eq!(starters_of(&inside).theirs, 0);
    assert_eq!(starters_of(&inside).ratio_mine, None);

    let lower = summary_of(
        compute(
            &conn,
            &Query {
                after: Some(100),
                before: Some(200),
                ..query(6)
            },
        )
        .expect("lower"),
    );
    assert_eq!(counts_of(&lower).total, 1);
    assert_eq!(counts_of(&lower).outgoing, 1);
    assert_eq!(starters_of(&lower).mine, 1);
    assert_eq!(reply_of(&lower).samples, 0);

    let empty = summary_of(
        compute(
            &conn,
            &Query {
                after: Some(200),
                before: Some(200),
                ..query(6)
            },
        )
        .expect("empty"),
    );
    assert_eq!(counts_of(&empty).total, 0);
    assert_eq!(reply_of(&empty).median_seconds, None);
    assert_eq!(reply_of(&empty).samples, 0);
    assert_eq!(starters_of(&empty).ratio_mine, None);
    assert_eq!(empty.by_hour.expect("hours"), [0; 24]);
    assert_eq!(empty.by_weekday.expect("weekdays"), [0; 7]);
    assert_eq!(empty.by_month.expect("months"), Vec::<MonthCount>::new());
}

#[test]
fn starter_gap_is_strict_and_each_chat_has_its_own_first_message() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_chat(&conn, 2, "b@x", "B", "direct", false);
    insert_message(&conn, 1, 1, 0, true, None, false);
    insert_message(&conn, 2, 1, 6 * 3600, true, None, false);
    insert_message(&conn, 3, 1, 6 * 3600 + 6 * 3600 + 1, true, None, false);
    insert_message(&conn, 4, 2, 50, false, Some("b@x"), false);

    let six = summary_of(compute(&conn, &query(6)).expect("six"));
    let at_six = starters_of(&six);
    assert_eq!(at_six.mine, 2);
    assert_eq!(at_six.theirs, 1);
    assert_eq!(at_six.ratio_mine, Some(2.0 / 3.0));

    let zero = summary_of(compute(&conn, &query(0)).expect("zero"));
    let at_zero = starters_of(&zero);
    assert_eq!(at_zero.mine, 3);
    assert_eq!(at_zero.theirs, 1);
    assert_eq!(at_zero.ratio_mine, Some(3.0 / 4.0));
}

#[test]
fn two_incoming_messages_are_not_a_reply() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_message(&conn, 1, 1, 0, false, Some("a@x"), false);
    insert_message(&conn, 2, 1, 100, false, Some("a@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    assert_eq!(reply_of(&summary).samples, 0);
    assert_eq!(reply_of(&summary).median_seconds, None);
}

#[test]
fn median_sorts_gaps_that_arrive_out_of_order() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    // Reply gaps in time order: 300, 10, 100. Unsorted, the middle value is 10.
    let gaps = [(0, 300), (301, 10), (312, 100)];
    let mut id = 1;
    for (out_at, gap) in gaps {
        insert_message(&conn, id, 1, out_at, true, None, false);
        id += 1;
        insert_message(&conn, id, 1, out_at + gap, false, Some("a@x"), false);
        id += 1;
    }
    let odd = summary_of(compute(&conn, &query(6)).expect("odd"));
    assert_eq!(reply_of(&odd).samples, 3);
    assert_eq!(reply_of(&odd).median_seconds, Some(100));

    insert_message(&conn, id, 1, 413, true, None, false);
    insert_message(&conn, id + 1, 1, 433, false, Some("a@x"), false);
    let even = summary_of(compute(&conn, &query(6)).expect("even"));
    // Sorted gaps 10, 20, 100, 300. The two middle values average to 60.
    assert_eq!(reply_of(&even).samples, 4);
    assert_eq!(reply_of(&even).median_seconds, Some(60));
}

#[test]
fn an_incoming_message_on_the_starter_boundary_is_not_a_starter() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_chat(&conn, 2, "b@x", "B", "direct", false);
    insert_message(&conn, 1, 1, 0, true, None, false);
    insert_message(&conn, 2, 1, 6 * 3600, false, Some("a@x"), false);
    insert_message(&conn, 3, 2, 0, true, None, false);
    insert_message(&conn, 4, 2, 6 * 3600 + 1, false, Some("b@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let starters = starters_of(&summary);
    assert_eq!(starters.mine, 2);
    assert_eq!(starters.theirs, 1);
}

#[test]
fn reply_gap_includes_86400_seconds_and_excludes_86401() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_chat(&conn, 2, "b@x", "B", "direct", false);
    insert_message(&conn, 1, 1, 0, true, None, false);
    insert_message(&conn, 2, 1, 86_400, false, Some("a@x"), false);
    insert_message(&conn, 3, 2, 0, true, None, false);
    insert_message(&conn, 4, 2, 86_401, false, Some("b@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let reply = reply_of(&summary);
    assert_eq!(reply.samples, 1);
    assert_eq!(reply.median_seconds, Some(86_400));
}

/// Hourly messages from 14 hours before a UTC month boundary through 14 hours
/// after it, plus one message at local midnight.
///
/// These buckets tell local time from UTC only when the host timezone is not UTC.
#[test]
fn local_buckets_cross_a_utc_month_boundary_and_local_midnight() {
    let boundary = OffsetDateTime::new_utc(
        Date::from_calendar_date(2026, Month::March, 1).expect("date"),
        Time::MIDNIGHT,
    )
    .unix_timestamp();
    let midnight = wa_mcp::index::time::parse("2026-06-17").expect("local midnight");
    let mut timed = Vec::new();
    for step in -14..=14 {
        timed.push((boundary + step * 3600, true));
    }
    timed.push((midnight, false));

    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    for (index, (ts, outgoing)) in timed.iter().enumerate() {
        let id = i64::try_from(index).expect("id") + 1;
        let sender = if *outgoing { None } else { Some("a@x") };
        insert_message(&conn, id, 1, *ts, *outgoing, sender, false);
    }
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    let (hours, weekdays, months) = buckets_from(&timed);
    assert_eq!(summary.by_hour.expect("hours"), hours);
    assert_eq!(summary.by_weekday.expect("weekdays"), weekdays);
    assert_eq!(summary.by_month.expect("months"), months);
    let (hour, _, _) = local_bucket(midnight);
    assert_eq!(hour, 0);
    assert!(hours.iter().sum::<i64>() == i64::try_from(timed.len()).expect("len"));
}

#[test]
fn equal_timestamps_are_ordered_by_ascending_id() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_message(&conn, 5, 1, 1000, true, None, false);
    insert_message(&conn, 2, 1, 1000, false, Some("a@x"), false);
    insert_message(&conn, 6, 1, 1010, false, Some("a@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    assert_eq!(reply_of(&summary).samples, 1);
    assert_eq!(reply_of(&summary).median_seconds, Some(10));
    assert_eq!(starters_of(&summary).mine, 0);
    assert_eq!(starters_of(&summary).theirs, 1);
}

#[test]
fn contact_scope_counts_incoming_everywhere_and_outgoing_only_in_the_direct_chat() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "ana@x", "Ana", "direct", false);
    insert_chat(&conn, 2, "team@g", "Team", "group", false);
    insert_chat(&conn, 3, "boa@x", "Boa", "direct", false);
    insert_chat(&conn, 4, "news@b", "News", "broadcast", false);
    insert_person(&conn, "ana@x", Some("Ana Gómez"));
    insert_person(&conn, "boa@x", Some("Boa"));
    // Outgoing rows stay the user's even when a sender jid is stored.
    let messages = [
        (1, 1, true, None),
        (2, 1, false, Some("ana@x")),
        (3, 1, false, Some("boa@x")),
        (4, 1, true, Some("ana@x")),
        (5, 2, true, None),
        (6, 2, false, Some("ana@x")),
        (7, 2, false, Some("boa@x")),
        (8, 2, false, Some("carlos@x")),
        (9, 3, true, None),
        (10, 3, false, Some("boa@x")),
        (11, 4, true, None),
        (12, 4, false, Some("ana@x")),
    ];
    for (id, chat_id, outgoing, sender) in messages {
        insert_message(&conn, id, chat_id, 1_000 + id, outgoing, sender, false);
    }

    let ana = summary_of(
        compute(
            &conn,
            &Query {
                contact: Some("ana@x"),
                ..query(6)
            },
        )
        .expect("ana"),
    );
    assert_eq!(counts_of(&ana).incoming, 3);
    assert_eq!(counts_of(&ana).outgoing, 2);
    assert_eq!(counts_of(&ana).total, 5);

    let missing = summary_of(
        compute(
            &conn,
            &Query {
                contact: Some("nobody@x"),
                ..query(6)
            },
        )
        .expect("missing contact"),
    );
    assert_eq!(counts_of(&missing).total, 0);

    let in_team = summary_of(
        compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Id(2)),
                contact: Some("ana@x"),
                ..query(6)
            },
        )
        .expect("team ana"),
    );
    assert_eq!(counts_of(&in_team).incoming, 1);
    assert_eq!(counts_of(&in_team).outgoing, 0);

    let by_contact = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Contact),
                top: Some(10),
                ..query(6)
            },
        )
        .expect("by contact"),
    );
    let jids: Vec<&str> = by_contact
        .iter()
        .map(|group| contact_jid(&group.key))
        .collect();
    assert_eq!(jids, ["ana@x", "boa@x", "carlos@x"]);
    assert_eq!(counts_of(&by_contact[0].summary).total, 5);
    assert_eq!(counts_of(&by_contact[1].summary).incoming, 3);
    assert_eq!(counts_of(&by_contact[1].summary).outgoing, 1);
    assert_eq!(counts_of(&by_contact[2].summary).total, 1);
    match &by_contact[0].key {
        GroupKey::Contact { name, .. } => assert_eq!(name.as_deref(), Some("Ana Gómez")),
        GroupKey::Chat { .. } => panic!("contact key"),
    }
    match &by_contact[2].key {
        GroupKey::Contact { name, .. } => assert!(name.is_none()),
        GroupKey::Chat { .. } => panic!("contact key"),
    }

    let by_chat = groups_of(
        compute(
            &conn,
            &Query {
                contact: Some("ana@x"),
                group_by: Some(GroupBy::Chat),
                top: Some(10),
                ..query(6)
            },
        )
        .expect("ana by chat"),
    );
    let ids: Vec<i64> = by_chat.iter().map(|group| chat_id(&group.key)).collect();
    assert_eq!(ids, [1, 2, 4]);
    assert_eq!(counts_of(&by_chat[0].summary).total, 3);
    assert_eq!(counts_of(&by_chat[1].summary).total, 1);
    assert_eq!(counts_of(&by_chat[2].summary).total, 1);
    match &by_chat[0].key {
        GroupKey::Chat { name, .. } => assert_eq!(name, "Ana"),
        GroupKey::Contact { .. } => panic!("chat key"),
    }
}

#[test]
fn group_by_chat_orders_by_total_then_smaller_id() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 9, "z@x", "aaa", "direct", false);
    insert_chat(&conn, 3, "a@x", "zzz", "direct", false);
    insert_chat(&conn, 4, "m@x", "mmm", "group", false);
    for id in [1, 2] {
        insert_message(&conn, id, 9, id, true, None, false);
    }
    for id in [3, 4] {
        insert_message(&conn, id, 3, id, true, None, false);
    }
    for id in 5..=9 {
        insert_message(&conn, id, 4, id, true, None, false);
    }
    let groups = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Chat),
                top: Some(2),
                ..query(6)
            },
        )
        .expect("groups"),
    );
    assert_eq!(
        groups
            .iter()
            .map(|group| chat_id(&group.key))
            .collect::<Vec<_>>(),
        [4, 3]
    );
    assert_eq!(counts_of(&groups[0].summary).total, 5);
    assert_eq!(counts_of(&groups[1].summary).total, 2);
}

#[test]
fn group_by_contact_orders_by_total_then_jid_bytes() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "room@g", "Room", "group", false);
    insert_person(&conn, "a@x", Some("middle"));
    insert_person(&conn, "B@x", Some("zzz"));
    insert_person(&conn, "b@x", Some("AAA"));
    for (id, sender) in [(1, "a@x"), (2, "a@x"), (3, "a@x"), (4, "B@x"), (5, "b@x")] {
        insert_message(&conn, id, 1, id, false, Some(sender), false);
    }
    let groups = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Contact),
                top: Some(2),
                ..query(6)
            },
        )
        .expect("groups"),
    );
    assert_eq!(
        groups
            .iter()
            .map(|group| contact_jid(&group.key))
            .collect::<Vec<_>>(),
        ["a@x", "B@x"]
    );
    match &groups[1].key {
        GroupKey::Contact { name, .. } => assert_eq!(name.as_deref(), Some("zzz")),
        GroupKey::Chat { .. } => panic!("contact key"),
    }
}

#[test]
fn two_outgoing_messages_are_not_a_reply() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_message(&conn, 1, 1, 0, true, None, false);
    insert_message(&conn, 2, 1, 100, true, None, false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    assert_eq!(reply_of(&summary).samples, 0);
    assert_eq!(reply_of(&summary).median_seconds, None);
}

#[test]
fn reply_lag_is_the_previous_row_in_the_same_chat() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_chat(&conn, 2, "b@x", "B", "direct", false);
    // Across both chats the (ts, id) order is incoming, outgoing, incoming.
    // Inside chat 2 the later incoming follows an incoming row, so it is not a reply.
    insert_message(&conn, 1, 2, 0, false, Some("b@x"), false);
    insert_message(&conn, 2, 1, 10, true, None, false);
    insert_message(&conn, 3, 2, 20, false, Some("b@x"), false);
    let summary = summary_of(compute(&conn, &query(6)).expect("stats"));
    assert_eq!(reply_of(&summary).samples, 0);
}

#[test]
fn chat_scope_grouped_by_chat_returns_only_that_chat() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_chat(&conn, 2, "b@x", "B", "direct", false);
    insert_message(&conn, 1, 1, 0, true, None, false);
    for id in 2..=4 {
        insert_message(&conn, id, 2, id, true, None, false);
    }
    let groups = groups_of(
        compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Id(1)),
                group_by: Some(GroupBy::Chat),
                top: Some(10),
                ..query(6)
            },
        )
        .expect("groups"),
    );
    assert_eq!(groups.len(), 1);
    assert_eq!(chat_id(&groups[0].key), 1);
    assert_eq!(counts_of(&groups[0].summary).total, 1);
}

#[test]
fn contact_top_keeps_the_final_total_when_the_leader_starts_last() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "room@g", "Room", "group", false);
    for (id, sender) in [(1, "a@x"), (2, "b@x"), (3, "m@x"), (4, "m@x"), (5, "m@x")] {
        insert_message(&conn, id, 1, id, false, Some(sender), false);
    }
    let groups = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Contact),
                top: Some(2),
                ..query(6)
            },
        )
        .expect("groups"),
    );
    assert_eq!(
        groups
            .iter()
            .map(|group| contact_jid(&group.key))
            .collect::<Vec<_>>(),
        ["m@x", "a@x"]
    );
    assert_eq!(counts_of(&groups[0].summary).total, 3);
    assert_eq!(counts_of(&groups[1].summary).total, 1);
}

/// Counts, reply gaps, medians, and starters below are hand-counted.
/// Hour, weekday, and month buckets use `local_bucket`.
/// Those buckets tell local time from UTC only when the host timezone is not UTC.
#[test]
fn grouped_summaries_match_hand_counted_boundaries() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "ana@x", "Ana", "direct", false);
    insert_chat(&conn, 2, "edge@x", "Edge", "direct", false);
    insert_chat(&conn, 3, "plus@x", "Plus", "direct", false);
    insert_chat(&conn, 4, "team@g", "Team", "group", false);
    insert_chat(&conn, 5, "team2@g", "Team Two", "group", false);
    insert_chat(&conn, 6, "clock@x", "Clock", "direct", false);
    insert_person(&conn, "ana@x", Some("Ana Gómez"));
    insert_person(&conn, "edge@x", Some("Edge"));
    insert_person(&conn, "plus@x", Some("Plus"));
    insert_person(&conn, "boa@x", Some("Boa"));
    insert_person(&conn, "clock@x", Some("Clock"));

    // Reply gaps, in time order: 300, 10, 100, 20, then 9 (excluded), 10, 86400, 86401 (excluded).
    // The two gaps past 6h are incoming starters. The first outgoing message is the other starter.
    let ana_rows = [
        (T0, true),
        (T0 + 300, false),
        (T0 + 301, true),
        (T0 + 311, false),
        (T0 + 312, true),
        (T0 + 412, false),
        (T0 + 413, true),
        (T0 + 433, false),
        (T0 + 434, true),
        (T0 + 443, false),
        (T0 + 444, true),
        (T0 + 454, false),
        (T0 + 455, true),
        (T0 + 455 + 86_400, false),
        (T0 + 455 + 86_400 + 1, true),
        (T0 + 455 + 86_400 + 1 + 86_401, false),
    ];
    let mut id = 1_i64;
    for (ts, outgoing) in ana_rows {
        let sender = if outgoing { None } else { Some("ana@x") };
        insert_message(&conn, id, 1, ts, outgoing, sender, false);
        id += 1;
    }
    // Outgoing on the starter boundary, then one second past it, in two direct chats.
    let edge_rows = [(T0, true), (T0 + 6 * 3600, true)];
    for (ts, outgoing) in edge_rows {
        insert_message(&conn, id, 2, ts, outgoing, None, false);
        id += 1;
    }
    let plus_rows = [(T0, true), (T0 + 6 * 3600 + 1, true)];
    for (ts, outgoing) in plus_rows {
        insert_message(&conn, id, 3, ts, outgoing, None, false);
        id += 1;
    }
    // Incoming on the starter boundary, then one second past it. Both follow an outgoing row,
    // so 21600 and 21601 are reply samples. Group outgoing is not a contact's message.
    let team_rows = [(T0, true), (T0 + 6 * 3600, false)];
    for (ts, outgoing) in team_rows {
        let sender = if outgoing { None } else { Some("ana@x") };
        insert_message(&conn, id, 4, ts, outgoing, sender, false);
        id += 1;
    }
    let team2_rows = [(T0, true), (T0 + 6 * 3600 + 1, false)];
    for (ts, outgoing) in team2_rows {
        let sender = if outgoing { None } else { Some("boa@x") };
        insert_message(&conn, id, 5, ts, outgoing, sender, false);
        id += 1;
    }

    let boundary = OffsetDateTime::new_utc(
        Date::from_calendar_date(2026, Month::March, 1).expect("date"),
        Time::MIDNIGHT,
    )
    .unix_timestamp();
    let midnight = wa_mcp::index::time::parse("2026-06-17").expect("local midnight");
    let mut clock_rows = Vec::new();
    for step in -14..=14 {
        clock_rows.push((boundary + step * 3600, true));
    }
    clock_rows.push((midnight, false));
    for &(ts, outgoing) in &clock_rows {
        let sender = if outgoing { None } else { Some("clock@x") };
        insert_message(&conn, id, 6, ts, outgoing, sender, false);
        id += 1;
    }

    let ana_gaps = [300_i64, 10, 100, 20, 10, 86_400];
    let ana = hand_summary(8, 8, &ana_rows, &ana_gaps, Some(60), 1, 2);
    let edge = hand_summary(0, 2, &edge_rows, &[], None, 1, 0);
    let plus = hand_summary(0, 2, &plus_rows, &[], None, 2, 0);
    let team = hand_summary(1, 1, &team_rows, &[6 * 3600], Some(6 * 3600), 1, 0);
    let team2 = hand_summary(1, 1, &team2_rows, &[6 * 3600 + 1], Some(6 * 3600 + 1), 1, 1);
    let clock = hand_summary(1, 29, &clock_rows, &[], None, 1, 1);
    let mut ana_timed = ana_rows.to_vec();
    ana_timed.push((T0 + 6 * 3600, false));
    let mut ana_contact_gaps = ana_gaps.to_vec();
    ana_contact_gaps.push(6 * 3600);
    let ana_contact = hand_summary(9, 8, &ana_timed, &ana_contact_gaps, Some(100), 1, 2);
    let boa = hand_summary(
        1,
        0,
        &[(T0 + 6 * 3600 + 1, false)],
        &[6 * 3600 + 1],
        Some(6 * 3600 + 1),
        0,
        1,
    );

    let by_chat = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Chat),
                top: Some(10),
                ..query(6)
            },
        )
        .expect("by chat"),
    );
    assert_eq!(
        by_chat
            .iter()
            .map(|group| match &group.key {
                GroupKey::Chat { id, name } => (*id, name.as_str()),
                GroupKey::Contact { .. } => panic!("chat key"),
            })
            .collect::<Vec<_>>(),
        [
            (6, "Clock"),
            (1, "Ana"),
            (2, "Edge"),
            (3, "Plus"),
            (4, "Team"),
            (5, "Team Two"),
        ]
    );
    assert_eq!(by_chat[0].summary, clock);
    assert_eq!(by_chat[1].summary, ana);
    assert_eq!(by_chat[2].summary, edge);
    assert_eq!(by_chat[3].summary, plus);
    assert_eq!(by_chat[4].summary, team);
    assert_eq!(by_chat[5].summary, team2);

    let by_contact = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Contact),
                top: Some(10),
                ..query(6)
            },
        )
        .expect("by contact"),
    );
    assert_eq!(
        by_contact
            .iter()
            .map(|group| match &group.key {
                GroupKey::Contact { jid, name } => (jid.as_str(), name.as_deref()),
                GroupKey::Chat { .. } => panic!("contact key"),
            })
            .collect::<Vec<_>>(),
        [
            ("clock@x", Some("Clock")),
            ("ana@x", Some("Ana Gómez")),
            ("edge@x", Some("Edge")),
            ("plus@x", Some("Plus")),
            ("boa@x", Some("Boa")),
        ]
    );
    assert_eq!(by_contact[0].summary, clock);
    assert_eq!(by_contact[1].summary, ana_contact);
    assert_eq!(by_contact[2].summary, edge);
    assert_eq!(by_contact[3].summary, plus);
    assert_eq!(by_contact[4].summary, boa);
}

#[test]
fn ranking_uses_message_total_when_reply_time_is_the_only_metric() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 10, "small@x", "Small", "direct", false);
    insert_chat(&conn, 11, "large@x", "Large", "direct", false);
    insert_message(&conn, 1, 10, 0, true, None, false);
    insert_message(&conn, 2, 10, 10, false, Some("small@x"), false);
    insert_message(&conn, 3, 11, 0, true, None, false);
    insert_message(&conn, 4, 11, 10, true, None, false);
    insert_message(&conn, 5, 11, 20, true, None, false);
    let only = [Metric::ReplyTime];
    let groups = groups_of(
        compute(
            &conn,
            &Query {
                metrics: Some(&only),
                group_by: Some(GroupBy::Chat),
                top: Some(1),
                ..query(6)
            },
        )
        .expect("groups"),
    );
    assert_eq!(groups.len(), 1);
    assert_eq!(chat_id(&groups[0].key), 11);
    assert!(groups[0].summary.counts.is_none());
    assert_eq!(reply_of(&groups[0].summary).samples, 0);
}

#[test]
fn omitted_top_is_ten_and_a_larger_top_stops_at_fifty() {
    let (_dir, conn) = open_index();
    for id in 1..=60 {
        insert_chat(
            &conn,
            id,
            &format!("c{id}@x"),
            &format!("n{id}"),
            "direct",
            false,
        );
        insert_message(&conn, id, id, T0, true, None, false);
    }
    let defaulted = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Chat),
                ..query(6)
            },
        )
        .expect("default top"),
    );
    assert_eq!(
        defaulted
            .iter()
            .map(|group| chat_id(&group.key))
            .collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    let capped = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Chat),
                top: Some(1_000),
                ..query(6)
            },
        )
        .expect("capped top"),
    );
    assert_eq!(capped.len(), 50);
    assert_eq!(chat_id(&capped[0].key), 1);
    assert_eq!(chat_id(&capped[49].key), 50);
    let none = groups_of(
        compute(
            &conn,
            &Query {
                group_by: Some(GroupBy::Chat),
                top: Some(0),
                ..query(6)
            },
        )
        .expect("zero top"),
    );
    assert!(none.is_empty());
}

#[test]
fn chat_refs_resolve_and_unknown_names_fail_with_the_chatref_error() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "Ana", "direct", false);
    insert_chat(&conn, 2, "b@x", "Anabel", "direct", false);
    insert_chat(&conn, 3, "c@x", "Ana María", "group", false);
    for (id, chat_id, n) in [(1, 1, 2), (10, 2, 1), (20, 3, 3)] {
        for offset in 0..n {
            insert_message(&conn, id + offset, chat_id, offset, true, None, false);
        }
    }
    let ana = summary_of(
        compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Name("ANA")),
                ..query(6)
            },
        )
        .expect("exact"),
    );
    assert_eq!(counts_of(&ana).total, 2);
    let prefix = summary_of(
        compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Name("Ana M")),
                ..query(6)
            },
        )
        .expect("prefix"),
    );
    assert_eq!(counts_of(&prefix).total, 3);
    let by_id = summary_of(
        compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Id(2)),
                ..query(6)
            },
        )
        .expect("id"),
    );
    assert_eq!(counts_of(&by_id).total, 1);

    let listed = [
        (1, "Ana".to_string()),
        (2, "Anabel".to_string()),
        (3, "Ana María".to_string()),
    ];
    for name in ["An", "   "] {
        let expected = chatref::resolve(&listed, &ChatRef::Name(name)).expect_err("unresolved");
        let err = compute(
            &conn,
            &Query {
                chat: Some(ChatRef::Name(name)),
                ..query(6)
            },
        )
        .expect_err("error");
        match &err {
            Error::Chat(got) => {
                assert_eq!(got, &expected);
                assert_eq!(err.to_string(), expected.to_string());
            }
            Error::Sqlite(sql) => panic!("{sql}"),
        }
    }
    let missing = chatref::resolve(&listed, &ChatRef::Id(9)).expect_err("missing");
    let err = compute(
        &conn,
        &Query {
            chat: Some(ChatRef::Id(9)),
            ..query(6)
        },
    )
    .expect_err("missing id");
    match &err {
        Error::Chat(got) => assert_eq!(got, &missing),
        Error::Sqlite(sql) => panic!("{sql}"),
    }
}

#[test]
fn metrics_left_out_are_absent() {
    let (_dir, conn) = open_index();
    insert_chat(&conn, 1, "a@x", "A", "direct", false);
    insert_message(&conn, 1, 1, T0, true, None, false);
    insert_message(&conn, 2, 1, T0 + 10, false, Some("a@x"), false);
    let only = [Metric::Counts];
    let summary = summary_of(
        compute(
            &conn,
            &Query {
                metrics: Some(&only),
                ..query(6)
            },
        )
        .expect("counts only"),
    );
    assert!(summary.counts.is_some());
    assert!(summary.by_hour.is_none());
    assert!(summary.by_weekday.is_none());
    assert!(summary.by_month.is_none());
    assert!(summary.reply_time.is_none());
    assert!(summary.starters.is_none());

    let summary = summary_of(
        compute(
            &conn,
            &Query {
                metrics: Some(&[]),
                top: Some(1),
                ..query(6)
            },
        )
        .expect("no metrics"),
    );
    assert!(summary.counts.is_none());
    assert!(summary.reply_time.is_none());
    assert!(summary.starters.is_none());
}

fn ts_strategy() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => 978_307_200i64..2_145_916_800,
        3 => 1_700_000_000i64..1_700_086_400,
        1 => Just(1_700_000_000i64),
        1 => Just(1_700_000_010i64),
        1 => Just(1_700_086_400i64),
        1 => Just(1_700_086_401i64),
    ]
}

fn name_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("%".to_string()),
        Just("Ana".to_string()),
        Just("é".to_string()),
        Just("🎉".to_string()),
        "[ -~]{0,12}",
    ]
}

#[derive(Clone, Debug)]
struct ChatRow {
    id: i64,
    jid: String,
    name: String,
    kind: &'static str,
    direct: bool,
}

#[derive(Clone, Debug)]
struct MsgRow {
    id: i64,
    chat_id: i64,
    ts: i64,
    outgoing: bool,
    sender: Option<String>,
}

#[derive(Clone, Debug)]
struct History {
    chats: Vec<ChatRow>,
    people: Vec<(String, Option<String>)>,
    messages: Vec<MsgRow>,
    chat_scope: Option<i64>,
    contact_scope: Option<String>,
    after: Option<i64>,
    before: Option<i64>,
    metrics: Option<Vec<Metric>>,
    group_by: Option<GroupBy>,
    top: Option<u32>,
    gap_hours: u32,
}

#[derive(Clone, Debug)]
struct Stored {
    chats: Vec<ChatRow>,
    people: Vec<(String, Option<String>)>,
    messages: Vec<MsgRow>,
}

#[derive(Clone, Debug)]
struct Picks {
    chat_index: Option<usize>,
    contact_index: Option<usize>,
    after_mode: u8,
    before_mode: u8,
    bound: i64,
    metrics: Option<Vec<Metric>>,
    group_by: Option<GroupBy>,
    top: Option<u32>,
    gap_hours: u32,
}

fn history_strategy() -> impl Strategy<Value = History> {
    (stored_strategy(), pick_strategy()).prop_map(|(stored, picks)| history_from(stored, picks))
}

fn stored_strategy() -> impl Strategy<Value = Stored> {
    (
        0i64..500_000_000,
        0usize..5,
        proptest::collection::vec(
            (
                name_strategy(),
                prop_oneof![Just("direct"), Just("group"), Just("broadcast")],
                0u8..3,
            ),
            5,
        ),
        0usize..14,
        proptest::collection::vec((ts_strategy(), any::<bool>(), 0usize..8), 14),
    )
        .prop_map(|(start, chat_n, chat_fields, msg_n, msg_fields)| {
            stored_from(start, chat_n, chat_fields, msg_n, msg_fields)
        })
}

fn stored_from(
    start: i64,
    chat_n: usize,
    chat_fields: Vec<(String, &'static str, u8)>,
    msg_n: usize,
    msg_fields: Vec<(i64, bool, usize)>,
) -> Stored {
    let mut chats = Vec::new();
    let mut people = Vec::new();
    for (index, (name, kind, name_mode)) in chat_fields.into_iter().take(chat_n).enumerate() {
        let id = start + i64::try_from(index).expect("chat count");
        let jid = format!("c{id}@t");
        if name_mode == 1 {
            people.push((jid.clone(), None));
        } else if name_mode == 2 {
            people.push((jid.clone(), Some(format!("p-{name}"))));
        }
        chats.push(ChatRow {
            id,
            jid,
            name,
            kind,
            direct: kind == "direct",
        });
    }
    let msg_n = if chats.is_empty() {
        0
    } else {
        msg_n.min(msg_fields.len())
    };
    let mut messages = Vec::with_capacity(msg_n);
    for (index, (ts, outgoing, sender_pick)) in msg_fields.into_iter().take(msg_n).enumerate() {
        let id = 50_000_000 + i64::try_from(index).expect("message count");
        let chat = &chats[index % chats.len()];
        let sender = if outgoing {
            None
        } else if sender_pick % (chats.len() + 1) == chats.len() {
            Some(format!("s{id}@t"))
        } else {
            Some(chats[sender_pick % chats.len()].jid.clone())
        };
        messages.push(MsgRow {
            id,
            chat_id: chat.id,
            ts,
            outgoing,
            sender,
        });
    }
    Stored {
        chats,
        people,
        messages,
    }
}

fn pick_strategy() -> impl Strategy<Value = Picks> {
    (
        prop_oneof![Just(None), (0usize..6).prop_map(Some)],
        prop_oneof![Just(None), (0usize..6).prop_map(Some)],
        prop_oneof![Just(0u8), Just(1), Just(2), Just(3)],
        prop_oneof![Just(0u8), Just(1), Just(2), Just(3)],
        978_307_200i64..2_145_916_800,
        prop_oneof![
            Just(None),
            proptest::collection::vec(metric_strategy(), 0..6).prop_map(Some),
        ],
        prop_oneof![
            Just(None),
            Just(Some(GroupBy::Chat)),
            Just(Some(GroupBy::Contact)),
        ],
        prop_oneof![
            Just(None),
            Just(Some(0u32)),
            Just(Some(1)),
            Just(Some(3)),
            Just(Some(10)),
            Just(Some(50)),
            Just(Some(80)),
            (0u32..60).prop_map(Some),
        ],
        prop_oneof![Just(0u32), Just(6), Just(24), 0u32..96, Just(10_000)],
    )
        .prop_map(
            |(
                chat_index,
                contact_index,
                after_mode,
                before_mode,
                bound,
                metrics,
                group_by,
                top,
                gap_hours,
            )| Picks {
                chat_index,
                contact_index,
                after_mode,
                before_mode,
                bound,
                metrics,
                group_by,
                top,
                gap_hours,
            },
        )
}

fn metric_strategy() -> impl Strategy<Value = Metric> {
    prop_oneof![
        Just(Metric::Counts),
        Just(Metric::ByHour),
        Just(Metric::ByWeekday),
        Just(Metric::ByMonth),
        Just(Metric::ReplyTime),
        Just(Metric::Starters),
    ]
}

fn history_from(stored: Stored, picks: Picks) -> History {
    let chat_count = stored.chats.len();
    let chat_scope = picks.chat_index.and_then(|index| {
        stored
            .chats
            .get(index % chat_count.max(1))
            .map(|chat| chat.id)
    });
    let chat_scope = if chat_count == 0 { None } else { chat_scope };
    let contact_scope = picks.contact_index.and_then(|index| {
        if chat_count == 0 {
            return None;
        }
        if index % (chat_count + 1) == chat_count {
            Some("missing@t".to_string())
        } else {
            Some(stored.chats[index % chat_count].jid.clone())
        }
    });
    let after = bound_at(picks.after_mode, picks.bound, &stored.messages);
    let before = bound_at(
        picks.before_mode,
        picks.bound.saturating_add(86_400),
        &stored.messages,
    );
    History {
        chats: stored.chats,
        people: stored.people,
        messages: stored.messages,
        chat_scope,
        contact_scope,
        after,
        before,
        metrics: picks.metrics,
        group_by: picks.group_by,
        top: picks.top,
        gap_hours: picks.gap_hours,
    }
}

fn top_len(top: Option<u32>) -> usize {
    top.unwrap_or(10).min(50) as usize
}

fn bound_at(mode: u8, bound: i64, messages: &[MsgRow]) -> Option<i64> {
    match mode {
        1 => messages.first().map(|message| message.ts),
        2 => messages.get(messages.len() / 2).map(|message| message.ts),
        3 => Some(bound),
        _ => None,
    }
}

fn contact_of<'a>(message: &'a MsgRow, chats: &'a [ChatRow]) -> Option<&'a str> {
    if !message.outgoing {
        return message.sender.as_deref();
    }
    let chat = chats.iter().find(|chat| chat.id == message.chat_id)?;
    if chat.direct {
        Some(chat.jid.as_str())
    } else {
        None
    }
}

fn message_kept(
    message: &MsgRow,
    chats: &[ChatRow],
    chat_scope: Option<i64>,
    contact: Option<&str>,
    after: Option<i64>,
    before: Option<i64>,
) -> bool {
    if chat_scope.is_some_and(|id| message.chat_id != id) {
        return false;
    }
    if after.is_some_and(|ts| message.ts < ts) || before.is_some_and(|ts| message.ts >= ts) {
        return false;
    }
    if let Some(contact) = contact {
        return contact_of(message, chats) == Some(contact);
    }
    true
}

fn with_previous(messages: &[MsgRow]) -> Vec<(&MsgRow, Option<&MsgRow>)> {
    let mut ordered: Vec<&MsgRow> = messages.iter().collect();
    ordered.sort_by(|left, right| {
        left.chat_id
            .cmp(&right.chat_id)
            .then(left.ts.cmp(&right.ts))
            .then(left.id.cmp(&right.id))
    });
    let mut pairs = Vec::with_capacity(ordered.len());
    let mut previous: Option<&MsgRow> = None;
    for message in ordered {
        let prev = previous.filter(|earlier| earlier.chat_id == message.chat_id);
        pairs.push((message, prev));
        previous = Some(message);
    }
    pairs
}

struct Spec {
    incoming: i64,
    outgoing: i64,
    hours: [i64; 24],
    weekdays: [i64; 7],
    months: Vec<MonthCount>,
    gaps: Vec<i64>,
    mine: i64,
    theirs: i64,
}

fn spec_of(
    pairs: &[(&MsgRow, Option<&MsgRow>)],
    keep: impl Fn(&MsgRow) -> bool,
    gap_secs: i64,
) -> Spec {
    let mut spec = Spec {
        incoming: 0,
        outgoing: 0,
        hours: [0; 24],
        weekdays: [0; 7],
        months: Vec::new(),
        gaps: Vec::new(),
        mine: 0,
        theirs: 0,
    };
    let mut months: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for &(message, prev) in pairs {
        if !keep(message) {
            continue;
        }
        if message.outgoing {
            spec.outgoing += 1;
        } else {
            spec.incoming += 1;
        }
        let (hour, weekday, month) = local_bucket(message.ts);
        spec.hours[hour] += 1;
        spec.weekdays[weekday] += 1;
        let entry = months.entry(month).or_insert((0, 0));
        if message.outgoing {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
        if let Some(gap) = reply_gap(message, prev) {
            spec.gaps.push(gap);
        }
        match starter_side(message, prev, gap_secs) {
            Some(true) => spec.mine += 1,
            Some(false) => spec.theirs += 1,
            None => {}
        }
    }
    spec.months = months
        .into_iter()
        .map(|(month, (incoming, outgoing))| MonthCount {
            month,
            incoming,
            outgoing,
        })
        .collect();
    spec
}

fn reply_gap(message: &MsgRow, prev: Option<&MsgRow>) -> Option<i64> {
    let prev = prev?;
    if message.outgoing || !prev.outgoing {
        return None;
    }
    let gap = message.ts.checked_sub(prev.ts)?;
    if (REPLY_MIN..=REPLY_MAX).contains(&gap) {
        Some(gap)
    } else {
        None
    }
}

fn starter_side(message: &MsgRow, prev: Option<&MsgRow>, gap_secs: i64) -> Option<bool> {
    let opens = match prev {
        None => true,
        Some(prev) => message
            .ts
            .checked_sub(prev.ts)
            .is_some_and(|gap| gap > gap_secs),
    };
    if opens { Some(message.outgoing) } else { None }
}

fn assert_summary(actual: &Summary, spec: &Spec, metrics: Option<&[Metric]>) {
    let on = |metric: Metric| metrics.is_none_or(|list| list.contains(&metric));
    if on(Metric::Counts) {
        assert_eq!(
            actual.counts.as_ref().expect("counts"),
            &Counts {
                incoming: spec.incoming,
                outgoing: spec.outgoing,
                total: spec.incoming + spec.outgoing,
            }
        );
    } else {
        assert!(actual.counts.is_none());
    }
    if on(Metric::ByHour) {
        assert_eq!(actual.by_hour.expect("hours"), spec.hours);
    } else {
        assert!(actual.by_hour.is_none());
    }
    if on(Metric::ByWeekday) {
        assert_eq!(actual.by_weekday.expect("weekdays"), spec.weekdays);
    } else {
        assert!(actual.by_weekday.is_none());
    }
    if on(Metric::ByMonth) {
        assert_eq!(
            actual.by_month.as_deref().expect("months"),
            spec.months.as_slice()
        );
    } else {
        assert!(actual.by_month.is_none());
    }
    if on(Metric::ReplyTime) {
        let reply = actual.reply_time.as_ref().expect("reply");
        assert_eq!(
            reply.samples,
            i64::try_from(spec.gaps.len()).expect("samples")
        );
        assert_eq!(reply.median_seconds, median_gap(&spec.gaps));
    } else {
        assert!(actual.reply_time.is_none());
    }
    if on(Metric::Starters) {
        let starters = actual.starters.as_ref().expect("starters");
        assert_eq!(starters.mine, spec.mine);
        assert_eq!(starters.theirs, spec.theirs);
        let total = spec.mine + spec.theirs;
        let ratio = (total != 0).then_some(spec.mine as f64 / total as f64);
        assert_eq!(starters.ratio_mine, ratio);
    } else {
        assert!(actual.starters.is_none());
    }
}

fn load(conn: &Connection, history: &History) {
    for chat in &history.chats {
        insert_chat(conn, chat.id, &chat.jid, &chat.name, chat.kind, false);
    }
    for (jid, name) in &history.people {
        insert_person(conn, jid, name.as_deref());
    }
    for message in &history.messages {
        insert_message(
            conn,
            message.id,
            message.chat_id,
            message.ts,
            message.outgoing,
            message.sender.as_deref(),
            false,
        );
    }
}

fn check_history(history: &History) {
    let (_dir, conn) = open_index();
    load(&conn, history);
    let metrics = history.metrics.as_deref();
    let stats = compute(
        &conn,
        &Query {
            chat: history.chat_scope.map(ChatRef::Id),
            contact: history.contact_scope.as_deref(),
            after: history.after,
            before: history.before,
            metrics,
            group_by: history.group_by,
            top: history.top,
            starter_gap_hours: history.gap_hours,
        },
    )
    .expect("stats");
    let pairs = with_previous(&history.messages);
    let gap_secs = i64::from(history.gap_hours) * 3600;
    let contact = history.contact_scope.as_deref();
    let kept = |message: &MsgRow| {
        message_kept(
            message,
            &history.chats,
            history.chat_scope,
            contact,
            history.after,
            history.before,
        )
    };
    match history.group_by {
        None => {
            let spec = spec_of(&pairs, kept, gap_secs);
            assert_summary(&summary_of(stats), &spec, metrics);
        }
        Some(GroupBy::Chat) => {
            let mut keys: Vec<(i64, String, i64)> = Vec::new();
            for chat in &history.chats {
                let total = pairs
                    .iter()
                    .filter(|(message, _)| kept(message) && message.chat_id == chat.id)
                    .count();
                if total > 0 {
                    keys.push((
                        chat.id,
                        chat.name.clone(),
                        i64::try_from(total).expect("total"),
                    ));
                }
            }
            keys.sort_by(|left, right| right.2.cmp(&left.2).then(left.0.cmp(&right.0)));
            let limit = top_len(history.top);
            keys.truncate(limit);
            let groups = groups_of(stats);
            assert_eq!(groups.len(), keys.len());
            for (group, (id, name, _)) in groups.iter().zip(&keys) {
                match &group.key {
                    GroupKey::Chat {
                        id: got_id,
                        name: got_name,
                    } => {
                        assert_eq!(*got_id, *id);
                        assert_eq!(got_name, name);
                    }
                    GroupKey::Contact { .. } => panic!("chat group"),
                }
                let spec = spec_of(
                    &pairs,
                    |message| kept(message) && message.chat_id == *id,
                    gap_secs,
                );
                assert_summary(&group.summary, &spec, metrics);
            }
        }
        Some(GroupBy::Contact) => {
            let mut totals: BTreeMap<String, i64> = BTreeMap::new();
            for (message, _) in &pairs {
                if !kept(message) {
                    continue;
                }
                if let Some(jid) = contact_of(message, &history.chats) {
                    *totals.entry(jid.to_string()).or_insert(0) += 1;
                }
            }
            let mut keys: Vec<(String, i64)> = totals.into_iter().collect();
            keys.sort_by(|left, right| {
                right
                    .1
                    .cmp(&left.1)
                    .then_with(|| left.0.as_bytes().cmp(right.0.as_bytes()))
            });
            let limit = top_len(history.top);
            keys.truncate(limit);
            let groups = groups_of(stats);
            assert_eq!(groups.len(), keys.len());
            for (group, (jid, _)) in groups.iter().zip(&keys) {
                match &group.key {
                    GroupKey::Contact { jid: got, name } => {
                        assert_eq!(got, jid);
                        let expected_name = history
                            .people
                            .iter()
                            .find(|(person, _)| person == jid)
                            .and_then(|(_, person_name)| person_name.clone());
                        assert_eq!(name, &expected_name);
                    }
                    GroupKey::Chat { .. } => panic!("contact group"),
                }
                let spec = spec_of(
                    &pairs,
                    |message| {
                        kept(message) && contact_of(message, &history.chats) == Some(jid.as_str())
                    },
                    gap_secs,
                );
                assert_summary(&group.summary, &spec, metrics);
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 40,
        ..ProptestConfig::default()
    })]

    #[test]
    fn stats_match_an_independent_spec(history in history_strategy()) {
        check_history(&history);
    }
}
