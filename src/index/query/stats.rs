//! Aggregate stats over indexed messages (FR-021).
//!
//! A reply sample is an incoming message whose previous message in the same chat
//! is outgoing and between 10 seconds and 24 hours earlier. Previous means the
//! prior row in `(ts, id)` order, including rows outside the date range and
//! outside a contact scope. The median of an even number of gaps is the mean of
//! the two middle values, rounded half up.
//!
//! A message starts a conversation when it is the first in its chat, or the gap
//! since the previous message is greater than `starter_gap_hours`. `ratio_mine`
//! is `mine / (mine + theirs)`, and is absent when that total is zero.
//!
//! Hour, weekday, and month buckets use SQLite `localtime`. Weekday index 0 is
//! Monday. A contact's messages are their incoming messages in every chat plus
//! the user's outgoing messages in that contact's direct chat. Groups are the
//! top totals, ties broken by ascending chat id or by jid bytes.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

use crate::index::chatref::{self, ChatRef, ResolveError};

const DEFAULT_TOP: u32 = 10;
const MAX_TOP: u32 = 50;
const REPLY_MIN_SECONDS: i64 = 10;
const REPLY_MAX_SECONDS: i64 = 24 * 3600;

const SEQUENCED: &str = "
WITH sequenced AS (
  SELECT
    m.id AS id,
    m.chat_id AS chat_id,
    m.ts AS ts,
    m.outgoing AS outgoing,
    m.sender_jid AS sender_jid,
    c.jid AS chat_jid,
    c.kind AS chat_kind,
    c.name AS chat_name,
    LAG(m.ts) OVER (PARTITION BY m.chat_id ORDER BY m.ts, m.id) AS prev_ts,
    LAG(m.outgoing) OVER (PARTITION BY m.chat_id ORDER BY m.ts, m.id) AS prev_out
  FROM message AS m
  JOIN chat AS c ON c.id = m.chat_id
  WHERE (?1 IS NULL OR m.chat_id = ?1)
)";

const SCOPE: &str = "
(?1 IS NULL OR chat_id = ?1)
AND (?2 IS NULL OR ts >= ?2)
AND (?3 IS NULL OR ts < ?3)";

/// One requested aggregate. Absent `Query::metrics` means all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Counts,
    ByHour,
    ByWeekday,
    ByMonth,
    ReplyTime,
    Starters,
}

/// Rank chats or contacts by messages in scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBy {
    Chat,
    Contact,
}

/// Filters for one stats read.
///
/// `metrics: None` asks for every metric. `top: None` asks for 10 groups, and a
/// larger top stops at 50. `starter_gap_hours` is the caller's configured gap.
#[derive(Debug)]
pub struct Query<'a> {
    pub chat: Option<ChatRef<'a>>,
    pub contact: Option<&'a str>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub metrics: Option<&'a [Metric]>,
    pub group_by: Option<GroupBy>,
    pub top: Option<u32>,
    pub starter_gap_hours: u32,
}

/// Ungrouped aggregates, or the top groups.
#[derive(Debug, PartialEq)]
pub enum Stats {
    Summary(Box<Summary>),
    Groups(Vec<Group>),
}

/// Metrics that were requested. Unrequested fields stay `None`.
#[derive(Debug, PartialEq)]
pub struct Summary {
    pub counts: Option<Counts>,
    pub by_hour: Option<[i64; 24]>,
    pub by_weekday: Option<[i64; 7]>,
    pub by_month: Option<Vec<MonthCount>>,
    pub reply_time: Option<ReplyTime>,
    pub starters: Option<Starters>,
}

/// Incoming and outgoing messages in scope.
#[derive(Debug, PartialEq, Eq)]
pub struct Counts {
    pub incoming: i64,
    pub outgoing: i64,
    pub total: i64,
}

/// Messages in one local calendar month.
#[derive(Debug, PartialEq, Eq)]
pub struct MonthCount {
    pub month: String,
    pub incoming: i64,
    pub outgoing: i64,
}

/// Median seconds for the other party to reply, and how many gaps that used.
#[derive(Debug, PartialEq, Eq)]
pub struct ReplyTime {
    pub median_seconds: Option<i64>,
    pub samples: i64,
}

/// Conversation starters. `ratio_mine` is absent when `mine + theirs` is zero.
#[derive(Debug, PartialEq)]
pub struct Starters {
    pub mine: i64,
    pub theirs: i64,
    pub ratio_mine: Option<f64>,
}

/// One ranked chat or contact.
#[derive(Debug, PartialEq)]
pub struct Group {
    pub key: GroupKey,
    pub summary: Summary,
}

/// Chat id and display name, or contact jid and address-book name.
#[derive(Debug, PartialEq, Eq)]
pub enum GroupKey {
    Chat { id: i64, name: String },
    Contact { jid: String, name: Option<String> },
}

/// A stats read failed.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    Chat(ResolveError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "{err}"),
            Self::Chat(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(err) => Some(err),
            Self::Chat(err) => Some(err),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

struct Bounds {
    chat_id: Option<i64>,
    contact: Option<String>,
    after: Option<i64>,
    before: Option<i64>,
}

/// Read the requested aggregates.
pub fn compute(conn: &Connection, query: &Query<'_>) -> Result<Stats, Error> {
    let chat_id = match &query.chat {
        Some(chat_ref) => Some(resolve_chat(conn, chat_ref)?),
        None => None,
    };
    let bounds = Bounds {
        chat_id,
        contact: query.contact.map(str::to_string),
        after: query.after,
        before: query.before,
    };
    match query.group_by {
        None => Ok(Stats::Summary(Box::new(summary(
            conn,
            &bounds,
            query.metrics,
            query.starter_gap_hours,
        )?))),
        Some(group_by) => Ok(Stats::Groups(groups(
            conn,
            &bounds,
            group_by,
            query.top,
            query.metrics,
            query.starter_gap_hours,
        )?)),
    }
}

fn resolve_chat(conn: &Connection, chat_ref: &ChatRef<'_>) -> Result<i64, Error> {
    let mut stmt = conn.prepare("SELECT id, name FROM chat")?;
    let mut rows = stmt.query([])?;
    let mut chats = Vec::new();
    while let Some(row) = rows.next()? {
        chats.push((row.get(0)?, row.get(1)?));
    }
    chatref::resolve(&chats, chat_ref).map_err(Error::Chat)
}

fn summary(
    conn: &Connection,
    bounds: &Bounds,
    metrics: Option<&[Metric]>,
    gap_hours: u32,
) -> Result<Summary, Error> {
    let mut bucket = Bucket::default();
    let gap_secs = i64::from(gap_hours) * 3600;
    for_each_scoped(conn, bounds, metrics, |_row, event| {
        absorb(&mut bucket, event, metrics, gap_secs);
        Ok(())
    })?;
    Ok(finish(&bucket, metrics))
}

fn wants(metrics: Option<&[Metric]>, metric: Metric) -> bool {
    match metrics {
        None => true,
        Some(list) => list.contains(&metric),
    }
}

fn groups(
    conn: &Connection,
    bounds: &Bounds,
    group_by: GroupBy,
    top: Option<u32>,
    metrics: Option<&[Metric]>,
    gap_hours: u32,
) -> Result<Vec<Group>, Error> {
    let limit = top_limit(top);
    if limit == 0 {
        return Ok(Vec::new());
    }
    // One LAG scan, then fold every in-scope row into its group. Re-running the
    // window per contact repeats that scan once for each of the top N groups.
    let gap_secs = i64::from(gap_hours) * 3600;
    match group_by {
        GroupBy::Chat => grouped_chats(conn, bounds, limit, metrics, gap_secs),
        GroupBy::Contact => grouped_contacts(conn, bounds, limit, metrics, gap_secs),
    }
}

fn top_limit(top: Option<u32>) -> usize {
    let value = top.unwrap_or(DEFAULT_TOP).min(MAX_TOP);
    usize::try_from(value).unwrap_or(usize::MAX)
}

#[derive(Default)]
struct Bucket {
    incoming: i64,
    outgoing: i64,
    hours: [i64; 24],
    weekdays: [i64; 7],
    months: BTreeMap<String, (i64, i64)>,
    gaps: Vec<i64>,
    mine: i64,
    theirs: i64,
}

struct Event {
    outgoing: bool,
    ts: i64,
    prev_ts: Option<i64>,
    prev_out: Option<i64>,
    hour: Option<i64>,
    dow: Option<i64>,
    month: Option<String>,
}

fn grouped_chats(
    conn: &Connection,
    bounds: &Bounds,
    limit: usize,
    metrics: Option<&[Metric]>,
    gap_secs: i64,
) -> Result<Vec<Group>, Error> {
    let mut chats: HashMap<i64, (String, Bucket)> = HashMap::new();
    for_each_scoped(conn, bounds, metrics, |row, event| {
        let chat_id: i64 = row.get(0)?;
        let bucket = match chats.entry(chat_id) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                let name: String = row.get(1)?;
                &mut slot.insert((name, Bucket::default())).1
            }
            std::collections::hash_map::Entry::Occupied(slot) => &mut slot.into_mut().1,
        };
        absorb(bucket, event, metrics, gap_secs);
        Ok(())
    })?;
    let mut ranked: Vec<(i64, String, Bucket)> = chats
        .into_iter()
        .map(|(id, (name, bucket))| (id, name, bucket))
        .collect();
    ranked.sort_by(|left, right| {
        right
            .2
            .total()
            .cmp(&left.2.total())
            .then(left.0.cmp(&right.0))
    });
    ranked.truncate(limit);
    Ok(ranked
        .into_iter()
        .map(|(id, name, bucket)| Group {
            key: GroupKey::Chat { id, name },
            summary: finish(&bucket, metrics),
        })
        .collect())
}

fn grouped_contacts(
    conn: &Connection,
    bounds: &Bounds,
    limit: usize,
    metrics: Option<&[Metric]>,
    gap_secs: i64,
) -> Result<Vec<Group>, Error> {
    let mut contacts: HashMap<String, Bucket> = HashMap::new();
    for_each_scoped(conn, bounds, metrics, |row, event| {
        let sender: Option<String> = row.get(6)?;
        let chat_jid: String = row.get(2)?;
        let chat_kind: String = row.get(3)?;
        let Some(jid) = contact_jid(event.outgoing, sender, &chat_kind, chat_jid) else {
            return Ok(());
        };
        absorb(contacts.entry(jid).or_default(), event, metrics, gap_secs);
        Ok(())
    })?;
    let mut ranked: Vec<(String, Bucket)> = contacts.into_iter().collect();
    ranked.sort_by(|left, right| {
        right
            .1
            .total()
            .cmp(&left.1.total())
            .then_with(|| left.0.as_bytes().cmp(right.0.as_bytes()))
    });
    ranked.truncate(limit);
    let mut groups = Vec::with_capacity(ranked.len());
    for (jid, bucket) in ranked {
        groups.push(Group {
            key: GroupKey::Contact {
                name: person_name(conn, &jid)?,
                jid,
            },
            summary: finish(&bucket, metrics),
        });
    }
    Ok(groups)
}

/// Contact attribution lives here only. A contact filter keeps that jid's
/// incoming messages in every chat, plus outgoing messages in their direct chat.
fn in_contact_scope(
    bounds: &Bounds,
    row: &rusqlite::Row<'_>,
    outgoing: bool,
) -> Result<bool, Error> {
    let Some(wanted) = bounds.contact.as_deref() else {
        return Ok(true);
    };
    let sender: Option<String> = row.get(6)?;
    let chat_jid: String = row.get(2)?;
    let chat_kind: String = row.get(3)?;
    Ok(contact_jid(outgoing, sender, &chat_kind, chat_jid).as_deref() == Some(wanted))
}

fn contact_jid(
    outgoing: bool,
    sender: Option<String>,
    chat_kind: &str,
    chat_jid: String,
) -> Option<String> {
    if !outgoing {
        return sender;
    }
    if chat_kind == "direct" {
        Some(chat_jid)
    } else {
        None
    }
}

fn person_name(conn: &Connection, jid: &str) -> Result<Option<String>, Error> {
    match conn.query_row("SELECT name FROM person WHERE jid = ?1", [jid], |row| {
        row.get(0)
    }) {
        Ok(name) => Ok(name),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn for_each_scoped(
    conn: &Connection,
    bounds: &Bounds,
    metrics: Option<&[Metric]>,
    mut visit: impl FnMut(&rusqlite::Row<'_>, Event) -> Result<(), Error>,
) -> Result<(), Error> {
    let sql = format!(
        "{SEQUENCED}
         SELECT chat_id, chat_name, chat_jid, chat_kind, ts, outgoing, sender_jid,
                prev_ts, prev_out,
                CAST(strftime('%H', ts, 'unixepoch', 'localtime') AS INTEGER),
                CAST(strftime('%w', ts, 'unixepoch', 'localtime') AS INTEGER),
                strftime('%Y-%m', ts, 'unixepoch', 'localtime')
         FROM sequenced
         WHERE {SCOPE}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(scope_params(bounds)))?;
    while let Some(row) = rows.next()? {
        let outgoing_flag: i64 = row.get(5)?;
        let outgoing = outgoing_flag != 0;
        if !in_contact_scope(bounds, row, outgoing)? {
            continue;
        }
        let event = Event {
            outgoing,
            ts: row.get(4)?,
            prev_ts: row.get(7)?,
            prev_out: row.get(8)?,
            hour: if wants(metrics, Metric::ByHour) {
                row.get(9)?
            } else {
                None
            },
            dow: if wants(metrics, Metric::ByWeekday) {
                row.get(10)?
            } else {
                None
            },
            month: if wants(metrics, Metric::ByMonth) {
                row.get(11)?
            } else {
                None
            },
        };
        visit(row, event)?;
    }
    Ok(())
}

fn absorb(bucket: &mut Bucket, event: Event, metrics: Option<&[Metric]>, gap_secs: i64) {
    if event.outgoing {
        bucket.outgoing += 1;
    } else {
        bucket.incoming += 1;
    }
    if wants(metrics, Metric::ByHour)
        && let Some(index) = event.hour.and_then(hour_index)
    {
        bucket.hours[index] += 1;
    }
    if wants(metrics, Metric::ByWeekday)
        && let Some(index) = event.dow.and_then(monday_index)
    {
        bucket.weekdays[index] += 1;
    }
    if wants(metrics, Metric::ByMonth)
        && let Some(month) = event.month
    {
        let entry = bucket.months.entry(month).or_insert((0, 0));
        if event.outgoing {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
    }
    if wants(metrics, Metric::ReplyTime)
        && let Some(gap) = reply_gap(event.outgoing, event.ts, event.prev_ts, event.prev_out)
    {
        bucket.gaps.push(gap);
    }
    if wants(metrics, Metric::Starters) && opens_conversation(event.ts, event.prev_ts, gap_secs) {
        if event.outgoing {
            bucket.mine += 1;
        } else {
            bucket.theirs += 1;
        }
    }
}

fn reply_gap(outgoing: bool, ts: i64, prev_ts: Option<i64>, prev_out: Option<i64>) -> Option<i64> {
    if outgoing {
        return None;
    }
    let prev_ts = prev_ts?;
    if prev_out? == 0 {
        return None;
    }
    let gap = ts.checked_sub(prev_ts)?;
    if (REPLY_MIN_SECONDS..=REPLY_MAX_SECONDS).contains(&gap) {
        Some(gap)
    } else {
        None
    }
}

fn opens_conversation(ts: i64, prev_ts: Option<i64>, gap_secs: i64) -> bool {
    match prev_ts {
        None => true,
        Some(prev) => ts.checked_sub(prev).is_some_and(|gap| gap > gap_secs),
    }
}

fn finish(bucket: &Bucket, metrics: Option<&[Metric]>) -> Summary {
    Summary {
        counts: wants(metrics, Metric::Counts).then(|| Counts {
            incoming: bucket.incoming,
            outgoing: bucket.outgoing,
            total: bucket.total(),
        }),
        by_hour: wants(metrics, Metric::ByHour).then_some(bucket.hours),
        by_weekday: wants(metrics, Metric::ByWeekday).then_some(bucket.weekdays),
        by_month: wants(metrics, Metric::ByMonth).then(|| {
            bucket
                .months
                .iter()
                .map(|(month, (incoming, outgoing))| MonthCount {
                    month: month.clone(),
                    incoming: *incoming,
                    outgoing: *outgoing,
                })
                .collect()
        }),
        reply_time: wants(metrics, Metric::ReplyTime).then(|| ReplyTime {
            median_seconds: median_seconds(&bucket.gaps),
            samples: i64::try_from(bucket.gaps.len()).unwrap_or(i64::MAX),
        }),
        starters: wants(metrics, Metric::Starters).then(|| Starters {
            mine: bucket.mine,
            theirs: bucket.theirs,
            ratio_mine: ratio_mine(bucket.mine, bucket.theirs),
        }),
    }
}

impl Bucket {
    fn total(&self) -> i64 {
        self.incoming + self.outgoing
    }
}

fn median_seconds(gaps: &[i64]) -> Option<i64> {
    if gaps.is_empty() {
        return None;
    }
    let mut ordered = gaps.to_vec();
    ordered.sort_unstable();
    let mid = ordered.len() / 2;
    if ordered.len() % 2 == 1 {
        return Some(ordered[mid]);
    }
    let lower = ordered[mid - 1];
    let upper = ordered[mid];
    let span = upper - lower;
    Some(lower + span / 2 + span % 2)
}

fn ratio_mine(mine: i64, theirs: i64) -> Option<f64> {
    let total = mine + theirs;
    if total == 0 {
        None
    } else {
        Some(mine as f64 / total as f64)
    }
}

fn hour_index(hour: i64) -> Option<usize> {
    if (0..24).contains(&hour) {
        Some(hour as usize)
    } else {
        None
    }
}

fn monday_index(sunday_based: i64) -> Option<usize> {
    if !(0..7).contains(&sunday_based) {
        return None;
    }
    Some(((sunday_based + 6) % 7) as usize)
}

fn scope_params(bounds: &Bounds) -> Vec<Value> {
    vec![
        match bounds.chat_id {
            Some(id) => Value::Integer(id),
            None => Value::Null,
        },
        match bounds.after {
            Some(ts) => Value::Integer(ts),
            None => Value::Null,
        },
        match bounds.before {
            Some(ts) => Value::Integer(ts),
            None => Value::Null,
        },
    ]
}
