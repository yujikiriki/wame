//! MCP tool parameters and outputs (`contracts/mcp-tools.md`).
//!
//! Message text is only [`MessageOut::text`]. A search snippet is only [`Hit::snippet`].
//! Index rows carry a Unix-second timestamp and an `outgoing` flag; these types carry an
//! ISO-8601 timestamp, `direction`, and sender `"me"` instead.
//!
//! Date inputs are `YYYY-MM-DD` (local midnight) or a full [`Timestamp`]. `after` is
//! inclusive and `before` is exclusive. Omitted inputs take the contract defaults, and so
//! does JSON null on those fields. A `limit` or `top` below 1 is read as 1, and a value
//! above its maximum is read as that maximum. A context window may be 0; above 50 it is 50.

use rmcp::schemars;
use schemars::JsonSchema;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

const PAGE_LIMIT_DEFAULT: u32 = 50;
const PAGE_LIMIT_MAX: u32 = 200;
const SEARCH_LIMIT_DEFAULT: u32 = 20;
const SEARCH_LIMIT_MAX: u32 = 100;
const CONTEXT_COUNT_DEFAULT: u32 = 5;
const CONTEXT_COUNT_MAX: u32 = 50;
const STATS_TOP_DEFAULT: u32 = 10;
const STATS_TOP_MAX: u32 = 50;

fn default_page_limit() -> u32 {
    PAGE_LIMIT_DEFAULT
}

fn default_search_limit() -> u32 {
    SEARCH_LIMIT_DEFAULT
}

fn default_context_count() -> u32 {
    CONTEXT_COUNT_DEFAULT
}

fn default_top() -> u32 {
    STATS_TOP_DEFAULT
}

fn deserialize_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn nullable_count<'de, D>(
    deserializer: D,
    min: u32,
    max: u32,
    default: u32,
) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(value) = Option::<u64>::deserialize(deserializer)? else {
        return Ok(default);
    };
    Ok(match u32::try_from(value) {
        Ok(narrow) => narrow.clamp(min, max),
        Err(_) => max,
    })
}

fn deserialize_page_limit<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    nullable_count(deserializer, 1, PAGE_LIMIT_MAX, PAGE_LIMIT_DEFAULT)
}

fn deserialize_search_limit<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    nullable_count(deserializer, 1, SEARCH_LIMIT_MAX, SEARCH_LIMIT_DEFAULT)
}

fn deserialize_context_count<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    nullable_count(deserializer, 0, CONTEXT_COUNT_MAX, CONTEXT_COUNT_DEFAULT)
}

fn deserialize_top<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    nullable_count(deserializer, 1, STATS_TOP_MAX, STATS_TOP_DEFAULT)
}

fn deserialize_deleted<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(D::Error::custom("deleted must be true"))
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn all_metrics() -> Vec<Metric> {
    vec![
        Metric::Counts,
        Metric::ByHour,
        Metric::ByWeekday,
        Metric::ByMonth,
        Metric::ReplyTime,
        Metric::Starters,
    ]
}

fn deserialize_metrics<'de, D>(deserializer: D) -> Result<Vec<Metric>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<Vec<Metric>>::deserialize(deserializer)? {
        Some(metrics) if !metrics.is_empty() => Ok(metrics),
        _ => Ok(all_metrics()),
    }
}

/// JSON Schema for a defaulted input: the value, or null for that default.
fn allow_schema_null(schema: &mut schemars::Schema) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if object.contains_key("$ref") {
        let current = Value::Object(std::mem::take(object));
        object.insert(
            "anyOf".to_string(),
            Value::Array(vec![current, serde_json::json!({"type": "null"})]),
        );
        return;
    }
    if let Some(instance_type) = object.get_mut("type") {
        match instance_type {
            Value::Array(items) => {
                let null = Value::from("null");
                if !items.contains(&null) {
                    items.push(null);
                }
            }
            Value::String(name) if name != "null" => {
                let current = std::mem::take(name);
                *instance_type = Value::Array(vec![Value::String(current), Value::from("null")]);
            }
            _ => {}
        }
    }
    if let Some(constant) = object.remove("const") {
        if !constant.is_null() {
            object.insert(
                "enum".to_string(),
                Value::Array(vec![constant, Value::Null]),
            );
        }
    } else if let Some(Value::Array(variants)) = object.get_mut("enum")
        && !variants.contains(&Value::Null)
    {
        variants.push(Value::Null);
    }
}

/// ISO 8601 timestamp with a numeric offset, for example `2026-03-14T21:05:00-05:00`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Timestamp(pub String);

/// Opaque page cursor. Callers pass it back unchanged.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Cursor(pub String);

/// Integer chat id, or a display name (exact, case-insensitive, otherwise a unique prefix).
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ChatRef {
    Id(i64),
    Name(String),
}

/// `in` or `out`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    In,
    Out,
}

/// Message type stored on [`MessageOut::kind`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Text,
    Image,
    Video,
    Audio,
    Voice,
    Document,
    Sticker,
    Location,
    Contact,
    Call,
    System,
    Deleted,
    Other,
}

/// The sender literal `"me"`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Me {
    #[serde(rename = "me")]
    Me,
}

/// `"me"`, or another person (`name` may be null).
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Sender {
    Me(Me),
    Person { name: Option<String>, jid: String },
}

/// File name and size for a media message. Either field may be absent.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Media {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Bytes. `Some(0)` is an empty file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
}

/// One message in tool output.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MessageOut {
    pub id: i64,
    pub chat_id: i64,
    pub chat_name: String,
    pub ts: Timestamp,
    pub sender: Sender,
    pub direction: Direction,
    pub kind: MessageKind,
    /// Body or caption. Null when the message has none.
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<i64>,
    /// Present only when the message was deleted for everyone.
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "deserialize_deleted"
    )]
    pub deleted: bool,
}

/// One page of `T`. `next_cursor` is omitted when this is the last page.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<Cursor>,
    pub truncated: bool,
}

/// `direct`, `group`, or `broadcast`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    Direct,
    Group,
    Broadcast,
}

/// Sort for [`ListChatsParams`]. Omitted means [`ChatSort::LastMessage`].
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatSort {
    #[default]
    LastMessage,
    Name,
    Count,
}

/// Arguments for `list_chats`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListChatsParams {
    /// Name substring. Omitted means every name.
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub kind: Option<ChatKind>,
    /// `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub active_since: Option<String>,
    /// Omitted or null means false.
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub include_archived: bool,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub sort: ChatSort,
    /// Omitted or null means 50. Below 1 is read as 1. Above 200 is read as 200.
    #[serde(
        default = "default_page_limit",
        deserialize_with = "deserialize_page_limit"
    )]
    #[schemars(range(min = 1, max = 200), transform = allow_schema_null)]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<Cursor>,
}

/// One chat in `list_chats`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChatOut {
    pub id: i64,
    pub name: String,
    pub kind: ChatKind,
    /// Null when the chat has no message.
    pub last_message_at: Option<Timestamp>,
    pub message_count: i64,
    pub archived: bool,
}

/// `asc` or `desc`. Omitted means [`MessageOrder::Asc`].
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageOrder {
    #[default]
    Asc,
    Desc,
}

/// Arguments for `get_chat_messages`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GetChatMessagesParams {
    pub chat: ChatRef,
    /// Inclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub after: Option<String>,
    /// Exclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub before: Option<String>,
    /// JID, display name, or `"me"`.
    #[serde(default)]
    pub sender: Option<String>,
    #[serde(default)]
    pub direction: Option<Direction>,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub order: MessageOrder,
    /// Omitted or null means 50. Below 1 is read as 1. Above 200 is read as 200.
    #[serde(
        default = "default_page_limit",
        deserialize_with = "deserialize_page_limit"
    )]
    #[schemars(range(min = 1, max = 200), transform = allow_schema_null)]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<Cursor>,
}

/// `relevance` or `date`. Omitted means [`Rank::Relevance`].
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    #[default]
    Relevance,
    Date,
}

/// Arguments for `search_messages`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchMessagesParams {
    pub query: String,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub chats: Vec<ChatRef>,
    /// JID, display name, or `"me"`.
    #[serde(default)]
    pub sender: Option<String>,
    /// Inclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub after: Option<String>,
    /// Exclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub direction: Option<Direction>,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub kinds: Vec<MessageKind>,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    #[schemars(transform = allow_schema_null)]
    pub rank: Rank,
    /// Omitted or null means 20. Below 1 is read as 1. Above 100 is read as 100.
    #[serde(
        default = "default_search_limit",
        deserialize_with = "deserialize_search_limit"
    )]
    #[schemars(range(min = 1, max = 100), transform = allow_schema_null)]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<Cursor>,
}

/// One search hit. `snippet` wraps each match in `[` `]`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Hit {
    pub message: MessageOut,
    /// Highlighted fragment. This is the only snippet field.
    pub snippet: String,
}

/// Arguments for `get_message_context`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GetMessageContextParams {
    pub message_id: i64,
    /// Omitted or null means 5. Zero is kept. Above 50 is read as 50.
    #[serde(
        default = "default_context_count",
        deserialize_with = "deserialize_context_count"
    )]
    #[schemars(range(min = 0, max = 50), transform = allow_schema_null)]
    pub before: u32,
    /// Omitted or null means 5. Zero is kept. Above 50 is read as 50.
    #[serde(
        default = "default_context_count",
        deserialize_with = "deserialize_context_count"
    )]
    #[schemars(range(min = 0, max = 50), transform = allow_schema_null)]
    pub after: u32,
}

/// Messages around one anchor, in the order given.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MessageContext {
    pub anchor_id: i64,
    pub messages: Vec<MessageOut>,
}

/// Arguments for `list_contacts`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListContactsParams {
    /// Name substring. Omitted means every name.
    #[serde(default)]
    pub query: Option<String>,
    /// Omitted or null means 50. Below 1 is read as 1. Above 200 is read as 200.
    #[serde(
        default = "default_page_limit",
        deserialize_with = "deserialize_page_limit"
    )]
    #[schemars(range(min = 1, max = 200), transform = allow_schema_null)]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<Cursor>,
}

/// A chat listed under a contact.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContactChat {
    pub id: i64,
    pub name: String,
}

/// One person in `list_contacts`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContactOut {
    pub jid: String,
    pub name: String,
    /// Null when the index has no phone number.
    pub phone: Option<String>,
    pub chats: Vec<ContactChat>,
}

/// One `get_stats` metric. Omitted `metrics` means every variant, in this order.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    Counts,
    ByHour,
    ByWeekday,
    ByMonth,
    ReplyTime,
    Starters,
}

/// `chat` or `contact`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    Chat,
    Contact,
}

/// `get_stats` scope. Omitted means the whole account.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatsScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatRef>,
    /// Contact JID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
}

/// Arguments for `get_stats`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GetStatsParams {
    #[serde(default)]
    pub scope: Option<StatsScope>,
    /// Inclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub after: Option<String>,
    /// Exclusive. `YYYY-MM-DD` or a full [`Timestamp`].
    #[serde(default)]
    pub before: Option<String>,
    /// Omitted, null, or `[]` means every [`Metric`], in contract order.
    #[serde(default = "all_metrics", deserialize_with = "deserialize_metrics")]
    #[schemars(transform = allow_schema_null)]
    pub metrics: Vec<Metric>,
    #[serde(default)]
    pub group_by: Option<GroupBy>,
    /// Omitted or null means 10. Below 1 is read as 1. Above 50 is read as 50.
    #[serde(default = "default_top", deserialize_with = "deserialize_top")]
    #[schemars(range(min = 1, max = 50), transform = allow_schema_null)]
    pub top: u32,
}

/// `in`, `out`, and `total` message counts.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Counts {
    #[serde(rename = "in")]
    pub incoming: i64,
    pub out: i64,
    pub total: i64,
}

/// One calendar month in the Mac's local time zone.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MonthCount {
    /// `YYYY-MM`.
    pub month: String,
    #[serde(rename = "in")]
    pub incoming: i64,
    pub out: i64,
}

/// Median time for the other party to reply to the user.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReplyTime {
    /// Null when `samples` is 0.
    pub median_seconds: Option<i64>,
    pub samples: i64,
}

/// Who sent the first message after a long gap.
#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Starters {
    pub mine: i64,
    pub theirs: i64,
    /// Null when there are no starters.
    pub ratio_mine: Option<f64>,
}

/// Metric sections. Absent sections are omitted from the JSON object.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatsMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
    /// 24 counts, index = local hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_hour: Option<[i64; 24]>,
    /// 7 counts, index 0 = Monday.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_weekday: Option<[i64; 7]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_month: Option<Vec<MonthCount>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_time: Option<ReplyTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starters: Option<Starters>,
}

/// `{id, name}` of a chat group.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChatKey {
    pub id: i64,
    pub name: String,
}

/// `{jid, name}` of a contact group.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContactKey {
    pub jid: String,
    pub name: String,
}

/// `key` inside one stats group: a chat or a contact.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum GroupKey {
    Chat { chat: ChatKey },
    Contact { contact: ContactKey },
}

/// One grouped stats row. Metric fields sit beside `key`.
#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatsGroup {
    pub key: GroupKey,
    #[serde(flatten)]
    pub metrics: StatsMetrics,
}

/// `get_stats` output.
///
/// Without `group_by`, set [`Stats::metrics`] and leave `groups` empty.
/// With `group_by`, set `groups` and leave `metrics` empty. The top `top` groups
/// are already selected by the caller.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stats {
    #[serde(flatten)]
    pub metrics: StatsMetrics,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<StatsGroup>>,
}

/// Arguments for `get_sync_status`. The tool takes none.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GetSyncStatusParams {}

/// `get_sync_status` output. Timestamp fields are null when the index has none.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SyncStatus {
    pub last_sync_at: Option<Timestamp>,
    pub newest_message_at: Option<Timestamp>,
    pub oldest_message_at: Option<Timestamp>,
    pub chats: i64,
    pub messages: i64,
    pub index_age_seconds: i64,
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rmcp::schemars::JsonSchema;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn parse<T: DeserializeOwned>(input: &str) -> T {
        serde_json::from_str(input).unwrap_or_else(|err| panic!("{input}: {err}"))
    }

    fn to_json<T: Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("value serializes")
    }

    fn schema_of<T: JsonSchema>() -> Value {
        serde_json::to_value(rmcp::schemars::schema_for!(T)).expect("schema serializes")
    }

    fn assert_generates<T: JsonSchema>(name: &str) {
        let schema = schema_of::<T>();
        assert!(
            schema.as_object().is_some_and(|object| !object.is_empty()),
            "{name} did not generate a schema: {schema}"
        );
    }

    fn field<'a>(schema: &'a Value, name: &str) -> &'a Value {
        schema
            .get("properties")
            .and_then(|props| props.get(name))
            .unwrap_or_else(|| panic!("missing property {name} in {schema}"))
    }

    fn maximum(schema: &Value, name: &str) -> u64 {
        field(schema, name)["maximum"]
            .as_u64()
            .unwrap_or_else(|| panic!("missing maximum for {name} in {}", field(schema, name)))
    }

    fn minimum(schema: &Value, name: &str) -> u64 {
        field(schema, name)["minimum"]
            .as_u64()
            .unwrap_or_else(|| panic!("missing minimum for {name} in {}", field(schema, name)))
    }

    fn schema_allows_null(schema: &Value) -> bool {
        let type_is_null = match schema.get("type") {
            Some(Value::Array(items)) => items.iter().any(|item| item == "null"),
            Some(Value::String(ty)) => ty == "null",
            _ => false,
        };
        let enum_has_null = schema
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(Value::is_null));
        let any_of_has_null = schema
            .get("anyOf")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(schema_allows_null));
        type_is_null || enum_has_null || any_of_has_null
    }

    fn required_names(schema: &Value) -> Vec<String> {
        schema
            .get("required")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Contract bounds. Not the deserializer: below `min` becomes `min`, above `max` becomes `max`.
    fn expected_bound(value: u64, min: u32, max: u32) -> u32 {
        if value > u64::from(max) {
            max
        } else if value < u64::from(min) {
            min
        } else {
            u32::try_from(value).expect("a value inside the bounds fits in u32")
        }
    }

    fn every_metric() -> Vec<Metric> {
        vec![
            Metric::Counts,
            Metric::ByHour,
            Metric::ByWeekday,
            Metric::ByMonth,
            Metric::ReplyTime,
            Metric::Starters,
        ]
    }

    fn spread_u64() -> impl Strategy<Value = u64> {
        prop_oneof![
            0u64..50,
            50u64..100,
            100u64..200,
            200u64..10_000,
            10_000u64..=u64::MAX,
        ]
    }

    fn sample_message(text: Option<&str>) -> MessageOut {
        MessageOut {
            id: 9,
            chat_id: 3,
            chat_name: "Ana".to_string(),
            ts: Timestamp("2026-03-14T21:05:00-05:00".to_string()),
            sender: Sender::Me(Me::Me),
            direction: Direction::Out,
            kind: MessageKind::Text,
            text: text.map(str::to_string),
            media: None,
            reply_to: None,
            deleted: false,
        }
    }

    #[test]
    fn timestamp_and_cursor_are_strings_preserved_byte_for_byte() {
        let ts = Timestamp("2026-03-14T21:05:00-05:00".to_string());
        assert_eq!(to_json(&ts), json!("2026-03-14T21:05:00-05:00"));
        assert_eq!(parse::<Timestamp>(r#""2026-03-14T21:05:00-05:00""#), ts);
        let cursor = Cursor("v1.ASC.10.20".to_string());
        assert_eq!(to_json(&cursor), json!("v1.ASC.10.20"));
        assert_eq!(parse::<Cursor>(r#""v1.ASC.10.20""#), cursor);
    }

    #[test]
    fn chat_ref_is_an_integer_id_or_an_unparsed_name() {
        assert_eq!(parse::<ChatRef>("42"), ChatRef::Id(42));
        assert_eq!(
            parse::<ChatRef>(r#""Ana""#),
            ChatRef::Name("Ana".to_string())
        );
        assert_eq!(parse::<ChatRef>(r#""42""#), ChatRef::Name("42".to_string()));
        assert_eq!(to_json(&ChatRef::Id(42)), json!(42));
        assert_eq!(to_json(&ChatRef::Name("Ana".to_string())), json!("Ana"));
    }

    #[test]
    fn sender_is_the_literal_me_or_a_person_object() {
        assert_eq!(parse::<Sender>(r#""me""#), Sender::Me(Me::Me));
        assert_eq!(to_json(&Sender::Me(Me::Me)), json!("me"));
        assert!(serde_json::from_str::<Sender>(r#""you""#).is_err());
        let person = Sender::Person {
            name: None,
            jid: "15551212@s.whatsapp.net".to_string(),
        };
        assert_eq!(
            to_json(&person),
            json!({"name": null, "jid": "15551212@s.whatsapp.net"})
        );
        assert_eq!(
            parse::<Sender>(r#"{"name":"Ana","jid":"15551212@s.whatsapp.net"}"#),
            Sender::Person {
                name: Some("Ana".to_string()),
                jid: "15551212@s.whatsapp.net".to_string(),
            }
        );
    }

    #[test]
    fn wire_enums_use_the_contract_spellings() {
        let directions = [(Direction::In, "in"), (Direction::Out, "out")];
        for (value, spelling) in directions {
            assert_eq!(to_json(&value), json!(spelling));
            assert_eq!(parse::<Direction>(&format!("\"{spelling}\"")), value);
        }
        let kinds = [
            (MessageKind::Text, "text"),
            (MessageKind::Image, "image"),
            (MessageKind::Video, "video"),
            (MessageKind::Audio, "audio"),
            (MessageKind::Voice, "voice"),
            (MessageKind::Document, "document"),
            (MessageKind::Sticker, "sticker"),
            (MessageKind::Location, "location"),
            (MessageKind::Contact, "contact"),
            (MessageKind::Call, "call"),
            (MessageKind::System, "system"),
            (MessageKind::Deleted, "deleted"),
            (MessageKind::Other, "other"),
        ];
        for (value, spelling) in kinds {
            assert_eq!(to_json(&value), json!(spelling), "{spelling}");
            assert_eq!(parse::<MessageKind>(&format!("\"{spelling}\"")), value);
        }
        assert!(serde_json::from_str::<MessageKind>(r#""nope""#).is_err());
        let chat_kinds = [
            (ChatKind::Direct, "direct"),
            (ChatKind::Group, "group"),
            (ChatKind::Broadcast, "broadcast"),
        ];
        for (value, spelling) in chat_kinds {
            assert_eq!(to_json(&value), json!(spelling));
            assert_eq!(parse::<ChatKind>(&format!("\"{spelling}\"")), value);
        }
        assert_eq!(to_json(&ChatSort::LastMessage), json!("last_message"));
        assert_eq!(to_json(&ChatSort::Name), json!("name"));
        assert_eq!(to_json(&ChatSort::Count), json!("count"));
        assert_eq!(to_json(&MessageOrder::Asc), json!("asc"));
        assert_eq!(to_json(&MessageOrder::Desc), json!("desc"));
        assert_eq!(to_json(&Rank::Relevance), json!("relevance"));
        assert_eq!(to_json(&Rank::Date), json!("date"));
        assert_eq!(to_json(&GroupBy::Chat), json!("chat"));
        assert_eq!(to_json(&GroupBy::Contact), json!("contact"));
        let metrics = [
            (Metric::Counts, "counts"),
            (Metric::ByHour, "by_hour"),
            (Metric::ByWeekday, "by_weekday"),
            (Metric::ByMonth, "by_month"),
            (Metric::ReplyTime, "reply_time"),
            (Metric::Starters, "starters"),
        ];
        for (value, spelling) in metrics {
            assert_eq!(to_json(&value), json!(spelling));
            assert_eq!(parse::<Metric>(&format!("\"{spelling}\"")), value);
        }
    }

    #[test]
    fn message_text_and_hit_snippet_are_their_own_fields() {
        let message = sample_message(Some("see you there"));
        assert_eq!(
            to_json(&message),
            json!({
                "id": 9,
                "chat_id": 3,
                "chat_name": "Ana",
                "ts": "2026-03-14T21:05:00-05:00",
                "sender": "me",
                "direction": "out",
                "kind": "text",
                "text": "see you there"
            })
        );
        assert_eq!(
            to_json(&sample_message(None)),
            json!({
                "id": 9,
                "chat_id": 3,
                "chat_name": "Ana",
                "ts": "2026-03-14T21:05:00-05:00",
                "sender": "me",
                "direction": "out",
                "kind": "text",
                "text": null
            })
        );

        let hit = Hit {
            message,
            snippet: "see [you] there".to_string(),
        };
        assert_eq!(
            to_json(&hit),
            json!({
                "message": {
                    "id": 9,
                    "chat_id": 3,
                    "chat_name": "Ana",
                    "ts": "2026-03-14T21:05:00-05:00",
                    "sender": "me",
                    "direction": "out",
                    "kind": "text",
                    "text": "see you there"
                },
                "snippet": "see [you] there"
            })
        );
    }

    #[test]
    fn media_reply_and_deleted_true_round_trip() {
        let mut message = sample_message(Some("caption"));
        message.kind = MessageKind::Image;
        message.direction = Direction::In;
        message.sender = Sender::Person {
            name: Some("Ana".to_string()),
            jid: "1@s.whatsapp.net".to_string(),
        };
        message.media = Some(Media {
            name: Some("a.jpg".to_string()),
            size: Some(0),
        });
        message.reply_to = Some(4);
        message.deleted = true;
        let json = to_json(&message);
        assert_eq!(
            json,
            json!({
                "id": 9,
                "chat_id": 3,
                "chat_name": "Ana",
                "ts": "2026-03-14T21:05:00-05:00",
                "sender": {"name": "Ana", "jid": "1@s.whatsapp.net"},
                "direction": "in",
                "kind": "image",
                "text": "caption",
                "media": {"name": "a.jpg", "size": 0},
                "reply_to": 4,
                "deleted": true
            })
        );
        assert_eq!(parse::<MessageOut>(&json.to_string()), message);

        let size_only = Media {
            name: None,
            size: Some(0),
        };
        assert_eq!(to_json(&size_only), json!({"size": 0}));
        assert!(
            serde_json::from_str::<MessageOut>(&{
                let mut without = json.clone();
                without["deleted"] = json!(false);
                without.to_string()
            })
            .is_err()
        );
    }

    #[test]
    fn page_omits_the_cursor_when_there_is_no_next_page() {
        let page = Page {
            items: vec![sample_message(Some("hi"))],
            next_cursor: None,
            truncated: false,
        };
        let json = to_json(&page);
        assert_eq!(json["items"][0]["text"], "hi");
        assert_eq!(json["truncated"], false);
        assert!(json.get("next_cursor").is_none());

        let continued = Page {
            items: Vec::<MessageOut>::new(),
            next_cursor: Some(Cursor("v1.asc.1.9".to_string())),
            truncated: true,
        };
        assert_eq!(
            to_json(&continued),
            json!({"items": [], "next_cursor": "v1.asc.1.9", "truncated": true})
        );
    }

    #[test]
    fn list_chats_defaults_and_limit_maximum() {
        let params = parse::<ListChatsParams>("{}");
        assert_eq!(params.query, None);
        assert_eq!(params.kind, None);
        assert_eq!(params.active_since, None);
        assert!(!params.include_archived);
        assert_eq!(params.sort, ChatSort::LastMessage);
        assert_eq!(params.limit, 50);
        assert_eq!(params.cursor, None);

        assert_eq!(parse::<ListChatsParams>(r#"{"limit":0}"#).limit, 1);
        assert_eq!(parse::<ListChatsParams>(r#"{"limit":200}"#).limit, 200);
        assert_eq!(parse::<ListChatsParams>(r#"{"limit":201}"#).limit, 200);
        let huge = format!(r#"{{"limit":{}}}"#, u64::MAX);
        assert_eq!(parse::<ListChatsParams>(&huge).limit, 200);
        assert!(serde_json::from_str::<ListChatsParams>(r#"{"limit":-1}"#).is_err());

        let filtered = parse::<ListChatsParams>(
            r#"{"query":"An","kind":"broadcast","active_since":"2026-03-14","include_archived":true,"sort":"count","cursor":"AbC"}"#,
        );
        assert_eq!(filtered.query.as_deref(), Some("An"));
        assert_eq!(filtered.kind, Some(ChatKind::Broadcast));
        assert_eq!(filtered.active_since.as_deref(), Some("2026-03-14"));
        assert!(filtered.include_archived);
        assert_eq!(filtered.sort, ChatSort::Count);
        assert_eq!(filtered.cursor, Some(Cursor("AbC".to_string())));
        assert_eq!(
            parse::<ListChatsParams>(r#"{"sort":"name"}"#).sort,
            ChatSort::Name
        );
        assert!(serde_json::from_str::<ListChatsParams>(r#"{"sort":"size"}"#).is_err());
    }

    #[test]
    fn get_chat_messages_defaults_dates_and_limit_maximum() {
        assert!(serde_json::from_str::<GetChatMessagesParams>("{}").is_err());
        let params = parse::<GetChatMessagesParams>(r#"{"chat":"Ana"}"#);
        assert_eq!(params.chat, ChatRef::Name("Ana".to_string()));
        assert_eq!(params.after, None);
        assert_eq!(params.before, None);
        assert_eq!(params.sender, None);
        assert_eq!(params.direction, None);
        assert_eq!(params.order, MessageOrder::Asc);
        assert_eq!(params.limit, 50);
        assert_eq!(params.cursor, None);

        let filtered = parse::<GetChatMessagesParams>(
            r#"{"chat":7,"after":"2026-03-14","before":"2026-03-14T21:05:00-05:00","sender":"me","direction":"in","order":"desc","cursor":"v1.desc.1.2"}"#,
        );
        assert_eq!(filtered.chat, ChatRef::Id(7));
        assert_eq!(filtered.after.as_deref(), Some("2026-03-14"));
        assert_eq!(
            filtered.before.as_deref(),
            Some("2026-03-14T21:05:00-05:00")
        );
        assert_eq!(filtered.sender.as_deref(), Some("me"));
        assert_eq!(filtered.direction, Some(Direction::In));
        assert_eq!(filtered.order, MessageOrder::Desc);
        assert_eq!(filtered.cursor, Some(Cursor("v1.desc.1.2".to_string())));

        assert_eq!(
            parse::<GetChatMessagesParams>(r#"{"chat":1,"limit":0}"#).limit,
            1
        );
        assert_eq!(
            parse::<GetChatMessagesParams>(r#"{"chat":1,"limit":200}"#).limit,
            200
        );
        assert_eq!(
            parse::<GetChatMessagesParams>(r#"{"chat":1,"limit":201}"#).limit,
            200
        );
        let huge = format!(r#"{{"chat":1,"limit":{}}}"#, u64::MAX);
        assert_eq!(parse::<GetChatMessagesParams>(&huge).limit, 200);
    }

    #[test]
    fn search_messages_defaults_filters_and_limit_maximum() {
        assert!(serde_json::from_str::<SearchMessagesParams>("{}").is_err());
        let params = parse::<SearchMessagesParams>(r#"{"query":"Reunión OR *"}"#);
        assert_eq!(params.query, "Reunión OR *");
        assert!(params.chats.is_empty());
        assert_eq!(params.sender, None);
        assert_eq!(params.direction, None);
        assert!(params.kinds.is_empty());
        assert_eq!(params.rank, Rank::Relevance);
        assert_eq!(params.limit, 20);

        let filtered = parse::<SearchMessagesParams>(
            r#"{"query":"q","chats":[1,"Ana"],"sender":"me","after":"2026-01-01","before":"2026-03-14T21:05:00-05:00","direction":"out","kinds":["image","text"],"rank":"date"}"#,
        );
        assert_eq!(
            filtered.chats,
            vec![ChatRef::Id(1), ChatRef::Name("Ana".to_string())]
        );
        assert_eq!(filtered.sender.as_deref(), Some("me"));
        assert_eq!(filtered.after.as_deref(), Some("2026-01-01"));
        assert_eq!(
            filtered.before.as_deref(),
            Some("2026-03-14T21:05:00-05:00")
        );
        assert_eq!(filtered.direction, Some(Direction::Out));
        assert_eq!(filtered.kinds, vec![MessageKind::Image, MessageKind::Text]);
        assert_eq!(filtered.rank, Rank::Date);

        assert_eq!(
            parse::<SearchMessagesParams>(r#"{"query":"q","limit":0}"#).limit,
            1
        );
        assert_eq!(
            parse::<SearchMessagesParams>(r#"{"query":"q","limit":100}"#).limit,
            100
        );
        assert_eq!(
            parse::<SearchMessagesParams>(r#"{"query":"q","limit":101}"#).limit,
            100
        );
        let huge = format!(r#"{{"query":"q","limit":{}}}"#, u64::MAX);
        assert_eq!(parse::<SearchMessagesParams>(&huge).limit, 100);
    }

    #[test]
    fn context_windows_default_to_5_and_clamp_at_50() {
        assert!(serde_json::from_str::<GetMessageContextParams>("{}").is_err());
        let params = parse::<GetMessageContextParams>(r#"{"message_id":9}"#);
        assert_eq!(params.message_id, 9);
        assert_eq!(params.before, 5);
        assert_eq!(params.after, 5);

        let before = parse::<GetMessageContextParams>(r#"{"message_id":9,"before":51}"#);
        assert_eq!(before.before, 50);
        assert_eq!(before.after, 5);
        let after = parse::<GetMessageContextParams>(r#"{"message_id":9,"after":0}"#);
        assert_eq!(after.before, 5);
        assert_eq!(after.after, 0);
        assert_eq!(
            parse::<GetMessageContextParams>(r#"{"message_id":9,"before":50,"after":50}"#),
            GetMessageContextParams {
                message_id: 9,
                before: 50,
                after: 50,
            }
        );
        let huge = format!(
            r#"{{"message_id":9,"before":{},"after":{}}}"#,
            u64::MAX,
            u64::MAX
        );
        let huge = parse::<GetMessageContextParams>(&huge);
        assert_eq!(huge.before, 50);
        assert_eq!(huge.after, 50);
    }

    #[test]
    fn message_context_keeps_the_given_message_order() {
        let mut first = sample_message(Some("second-id"));
        first.id = 2;
        let mut second = sample_message(Some("first-id"));
        second.id = 1;
        let context = MessageContext {
            anchor_id: 2,
            messages: vec![first, second],
        };
        assert_eq!(
            to_json(&context),
            json!({
                "anchor_id": 2,
                "messages": [
                    {
                        "id": 2,
                        "chat_id": 3,
                        "chat_name": "Ana",
                        "ts": "2026-03-14T21:05:00-05:00",
                        "sender": "me",
                        "direction": "out",
                        "kind": "text",
                        "text": "second-id"
                    },
                    {
                        "id": 1,
                        "chat_id": 3,
                        "chat_name": "Ana",
                        "ts": "2026-03-14T21:05:00-05:00",
                        "sender": "me",
                        "direction": "out",
                        "kind": "text",
                        "text": "first-id"
                    }
                ]
            })
        );
    }

    #[test]
    fn list_contacts_defaults_and_contact_shape() {
        let params = parse::<ListContactsParams>("{}");
        assert_eq!(params.query, None);
        assert_eq!(params.limit, 50);
        assert_eq!(params.cursor, None);
        assert_eq!(parse::<ListContactsParams>(r#"{"limit":201}"#).limit, 200);
        assert_eq!(parse::<ListContactsParams>(r#"{"limit":200}"#).limit, 200);
        let huge = format!(r#"{{"limit":{}}}"#, u64::MAX);
        assert_eq!(parse::<ListContactsParams>(&huge).limit, 200);

        let contact = ContactOut {
            jid: "1@s.whatsapp.net".to_string(),
            name: "Ana".to_string(),
            phone: None,
            chats: vec![ContactChat {
                id: 3,
                name: "Ana".to_string(),
            }],
        };
        assert_eq!(
            to_json(&contact),
            json!({
                "jid": "1@s.whatsapp.net",
                "name": "Ana",
                "phone": null,
                "chats": [{"id": 3, "name": "Ana"}]
            })
        );
        assert_eq!(parse::<ContactOut>(&to_json(&contact).to_string()), contact);
    }

    #[test]
    fn stats_defaults_subset_and_top_maximum() {
        let params = parse::<GetStatsParams>("{}");
        assert_eq!(params.scope, None);
        assert_eq!(params.after, None);
        assert_eq!(params.before, None);
        assert_eq!(params.group_by, None);
        assert_eq!(params.top, 10);
        assert_eq!(params.metrics, every_metric());

        let subset = parse::<GetStatsParams>(
            r#"{"metrics":["reply_time","counts"],"group_by":"contact","top":1,"scope":{"chat":"Ana","contact":"1@s.whatsapp.net"},"after":"2026-03-14"}"#,
        );
        assert_eq!(subset.metrics, vec![Metric::ReplyTime, Metric::Counts]);
        assert_eq!(subset.group_by, Some(GroupBy::Contact));
        assert_eq!(subset.top, 1);
        assert_eq!(
            subset.scope,
            Some(StatsScope {
                chat: Some(ChatRef::Name("Ana".to_string())),
                contact: Some("1@s.whatsapp.net".to_string()),
            })
        );
        assert_eq!(subset.after.as_deref(), Some("2026-03-14"));
        assert_eq!(
            parse::<GetStatsParams>(r#"{"metrics":[]}"#).metrics,
            every_metric()
        );
        assert_eq!(
            parse::<GetStatsParams>(r#"{"metrics":null}"#).metrics,
            every_metric()
        );
        assert!(serde_json::from_str::<GetStatsParams>(r#"{"metrics":["nope"]}"#).is_err());

        assert_eq!(parse::<GetStatsParams>(r#"{"top":50}"#).top, 50);
        assert_eq!(parse::<GetStatsParams>(r#"{"top":51}"#).top, 50);
        assert_eq!(parse::<GetStatsParams>(r#"{"top":0}"#).top, 1);
        let huge = format!(r#"{{"top":{}}}"#, u64::MAX);
        assert_eq!(parse::<GetStatsParams>(&huge).top, 50);
    }

    #[test]
    fn stats_summary_and_grouped_objects_match_the_contract() {
        let mut hours = [0_i64; 24];
        hours[21] = 4;
        let mut weekdays = [0_i64; 7];
        weekdays[0] = 2;
        let summary = Stats {
            metrics: StatsMetrics {
                counts: Some(Counts {
                    incoming: 1,
                    out: 2,
                    total: 3,
                }),
                by_hour: Some(hours),
                by_weekday: Some(weekdays),
                by_month: Some(vec![MonthCount {
                    month: "2026-03".to_string(),
                    incoming: 1,
                    out: 2,
                }]),
                reply_time: Some(ReplyTime {
                    median_seconds: None,
                    samples: 0,
                }),
                starters: Some(Starters {
                    mine: 1,
                    theirs: 3,
                    ratio_mine: Some(0.25),
                }),
            },
            groups: None,
        };
        let mut expected_hours = vec![0; 24];
        expected_hours[21] = 4;
        assert_eq!(
            to_json(&summary),
            json!({
                "counts": {"in": 1, "out": 2, "total": 3},
                "by_hour": expected_hours,
                "by_weekday": [2, 0, 0, 0, 0, 0, 0],
                "by_month": [{"month": "2026-03", "in": 1, "out": 2}],
                "reply_time": {"median_seconds": null, "samples": 0},
                "starters": {"mine": 1, "theirs": 3, "ratio_mine": 0.25}
            })
        );
        assert_eq!(to_json(&Stats::default()), json!({}));
        assert_eq!(
            to_json(&Stats {
                metrics: StatsMetrics {
                    counts: Some(Counts {
                        incoming: 1,
                        out: 2,
                        total: 3,
                    }),
                    ..StatsMetrics::default()
                },
                groups: None,
            }),
            json!({"counts": {"in": 1, "out": 2, "total": 3}})
        );
        assert!(
            serde_json::from_str::<Stats>(&{
                let mut short = to_json(&summary);
                short["by_hour"] = json!([0]);
                short.to_string()
            })
            .is_err()
        );

        let grouped = Stats {
            metrics: StatsMetrics::default(),
            groups: Some(vec![StatsGroup {
                key: GroupKey::Chat {
                    chat: ChatKey {
                        id: 3,
                        name: "Ana".to_string(),
                    },
                },
                metrics: StatsMetrics {
                    counts: Some(Counts {
                        incoming: 4,
                        out: 0,
                        total: 4,
                    }),
                    ..StatsMetrics::default()
                },
            }]),
        };
        assert_eq!(
            to_json(
                &grouped
                    .groups
                    .as_ref()
                    .expect("group")
                    .first()
                    .expect("row")
            ),
            json!({
                "key": {"chat": {"id": 3, "name": "Ana"}},
                "counts": {"in": 4, "out": 0, "total": 4}
            })
        );
        assert_eq!(
            to_json(&grouped),
            json!({
                "groups": [{
                    "key": {"chat": {"id": 3, "name": "Ana"}},
                    "counts": {"in": 4, "out": 0, "total": 4}
                }]
            })
        );

        let contact = GroupKey::Contact {
            contact: ContactKey {
                jid: "1@s.whatsapp.net".to_string(),
                name: "Ana".to_string(),
            },
        };
        assert_eq!(
            to_json(&contact),
            json!({"contact": {"jid": "1@s.whatsapp.net", "name": "Ana"}})
        );
    }

    #[test]
    fn chat_out_and_sync_status_use_iso_timestamps() {
        let chat = ChatOut {
            id: 3,
            name: "Ana".to_string(),
            kind: ChatKind::Direct,
            last_message_at: None,
            message_count: 0,
            archived: false,
        };
        assert_eq!(
            to_json(&chat),
            json!({
                "id": 3,
                "name": "Ana",
                "kind": "direct",
                "last_message_at": null,
                "message_count": 0,
                "archived": false
            })
        );

        let status = SyncStatus {
            last_sync_at: Some(Timestamp("2026-03-14T21:05:00-05:00".to_string())),
            newest_message_at: None,
            oldest_message_at: None,
            chats: 1,
            messages: 0,
            index_age_seconds: 12,
            warnings: vec!["unknown message type".to_string()],
        };
        assert_eq!(
            to_json(&status),
            json!({
                "last_sync_at": "2026-03-14T21:05:00-05:00",
                "newest_message_at": null,
                "oldest_message_at": null,
                "chats": 1,
                "messages": 0,
                "index_age_seconds": 12,
                "warnings": ["unknown message type"]
            })
        );
        assert_eq!(parse::<SyncStatus>(&to_json(&status).to_string()), status);

        assert_eq!(parse::<GetSyncStatusParams>("{}"), GetSyncStatusParams {});
        assert_eq!(to_json(&GetSyncStatusParams {}), json!({}));
    }

    #[test]
    fn null_on_a_defaulted_input_uses_the_contract_default() {
        let chats =
            parse::<ListChatsParams>(r#"{"limit":null,"include_archived":null,"sort":null}"#);
        assert_eq!(chats.limit, 50);
        assert!(!chats.include_archived);
        assert_eq!(chats.sort, ChatSort::LastMessage);

        let messages = parse::<GetChatMessagesParams>(
            r#"{"chat":1,"limit":null,"order":null,"after":null,"before":null}"#,
        );
        assert_eq!(messages.limit, 50);
        assert_eq!(messages.order, MessageOrder::Asc);
        assert_eq!(messages.after, None);
        assert_eq!(messages.before, None);

        let search = parse::<SearchMessagesParams>(
            r#"{"query":"q","limit":null,"rank":null,"chats":null,"kinds":null,"after":null,"before":null}"#,
        );
        assert_eq!(search.limit, 20);
        assert_eq!(search.rank, Rank::Relevance);
        assert!(search.chats.is_empty());
        assert!(search.kinds.is_empty());
        assert_eq!(search.after, None);
        assert_eq!(search.before, None);

        let context =
            parse::<GetMessageContextParams>(r#"{"message_id":9,"before":null,"after":null}"#);
        assert_eq!(context.before, 5);
        assert_eq!(context.after, 5);

        assert_eq!(parse::<ListContactsParams>(r#"{"limit":null}"#).limit, 50);

        let stats =
            parse::<GetStatsParams>(r#"{"top":null,"metrics":null,"after":null,"before":null}"#);
        assert_eq!(stats.top, 10);
        assert_eq!(stats.metrics, every_metric());
        assert_eq!(stats.after, None);
        assert_eq!(stats.before, None);
    }

    #[test]
    fn every_tool_type_generates_a_schema() {
        assert_generates::<Timestamp>("Timestamp");
        assert_generates::<Cursor>("Cursor");
        assert_generates::<ChatRef>("ChatRef");
        assert_generates::<Direction>("Direction");
        assert_generates::<MessageKind>("MessageKind");
        assert_generates::<Me>("Me");
        assert_generates::<Sender>("Sender");
        assert_generates::<Media>("Media");
        assert_generates::<MessageOut>("MessageOut");
        assert_generates::<Page<ChatOut>>("Page<ChatOut>");
        assert_generates::<Page<MessageOut>>("Page<MessageOut>");
        assert_generates::<Page<Hit>>("Page<Hit>");
        assert_generates::<Page<ContactOut>>("Page<ContactOut>");
        assert_generates::<ChatKind>("ChatKind");
        assert_generates::<ChatSort>("ChatSort");
        assert_generates::<ListChatsParams>("ListChatsParams");
        assert_generates::<ChatOut>("ChatOut");
        assert_generates::<MessageOrder>("MessageOrder");
        assert_generates::<GetChatMessagesParams>("GetChatMessagesParams");
        assert_generates::<Rank>("Rank");
        assert_generates::<SearchMessagesParams>("SearchMessagesParams");
        assert_generates::<Hit>("Hit");
        assert_generates::<GetMessageContextParams>("GetMessageContextParams");
        assert_generates::<MessageContext>("MessageContext");
        assert_generates::<ListContactsParams>("ListContactsParams");
        assert_generates::<ContactChat>("ContactChat");
        assert_generates::<ContactOut>("ContactOut");
        assert_generates::<Metric>("Metric");
        assert_generates::<GroupBy>("GroupBy");
        assert_generates::<StatsScope>("StatsScope");
        assert_generates::<GetStatsParams>("GetStatsParams");
        assert_generates::<Counts>("Counts");
        assert_generates::<MonthCount>("MonthCount");
        assert_generates::<ReplyTime>("ReplyTime");
        assert_generates::<Starters>("Starters");
        assert_generates::<StatsMetrics>("StatsMetrics");
        assert_generates::<ChatKey>("ChatKey");
        assert_generates::<ContactKey>("ContactKey");
        assert_generates::<GroupKey>("GroupKey");
        assert_generates::<StatsGroup>("StatsGroup");
        assert_generates::<Stats>("Stats");
        assert_generates::<GetSyncStatusParams>("GetSyncStatusParams");
        assert_generates::<SyncStatus>("SyncStatus");

        let timestamp = schema_of::<Timestamp>();
        assert_eq!(timestamp["type"], "string", "{timestamp}");
        let cursor = schema_of::<Cursor>();
        assert_eq!(cursor["type"], "string", "{cursor}");

        let message = schema_of::<MessageOut>();
        assert!(field(&message, "text").is_object(), "{message}");
        assert!(message["properties"].get("snippet").is_none(), "{message}");
        let hit = schema_of::<Hit>();
        assert!(field(&hit, "snippet").is_object(), "{hit}");
        assert!(field(&hit, "message").is_object(), "{hit}");
        assert!(hit["properties"].get("text").is_none(), "{hit}");

        let chats = schema_of::<ListChatsParams>();
        assert_eq!(maximum(&chats, "limit"), 200);
        assert_eq!(minimum(&chats, "limit"), 1);
        assert!(schema_allows_null(field(&chats, "limit")), "{chats}");
        assert!(
            schema_allows_null(field(&chats, "include_archived")),
            "{chats}"
        );
        assert!(schema_allows_null(field(&chats, "sort")), "{chats}");
        assert!(!required_names(&chats).iter().any(|name| name == "limit"));
        let messages = schema_of::<GetChatMessagesParams>();
        assert_eq!(maximum(&messages, "limit"), 200);
        assert_eq!(minimum(&messages, "limit"), 1);
        assert!(schema_allows_null(field(&messages, "limit")), "{messages}");
        assert!(schema_allows_null(field(&messages, "order")), "{messages}");
        assert!(schema_allows_null(field(&messages, "after")), "{messages}");
        assert!(schema_allows_null(field(&messages, "before")), "{messages}");
        assert!(required_names(&messages).iter().any(|name| name == "chat"));
        let search = schema_of::<SearchMessagesParams>();
        assert_eq!(maximum(&search, "limit"), 100);
        assert_eq!(minimum(&search, "limit"), 1);
        assert!(schema_allows_null(field(&search, "limit")), "{search}");
        assert!(schema_allows_null(field(&search, "rank")), "{search}");
        assert!(schema_allows_null(field(&search, "chats")), "{search}");
        assert!(schema_allows_null(field(&search, "kinds")), "{search}");
        assert!(schema_allows_null(field(&search, "after")), "{search}");
        assert!(schema_allows_null(field(&search, "before")), "{search}");
        assert!(required_names(&search).iter().any(|name| name == "query"));
        assert!(!required_names(&search).iter().any(|name| name == "limit"));
        let context = schema_of::<GetMessageContextParams>();
        assert_eq!(maximum(&context, "before"), 50);
        assert_eq!(maximum(&context, "after"), 50);
        assert_eq!(minimum(&context, "before"), 0);
        assert_eq!(minimum(&context, "after"), 0);
        assert!(schema_allows_null(field(&context, "before")), "{context}");
        assert!(schema_allows_null(field(&context, "after")), "{context}");
        assert!(
            required_names(&context)
                .iter()
                .any(|name| name == "message_id")
        );
        let contacts = schema_of::<ListContactsParams>();
        assert_eq!(maximum(&contacts, "limit"), 200);
        assert_eq!(minimum(&contacts, "limit"), 1);
        assert!(schema_allows_null(field(&contacts, "limit")), "{contacts}");
        let stats = schema_of::<GetStatsParams>();
        assert_eq!(maximum(&stats, "top"), 50);
        assert_eq!(minimum(&stats, "top"), 1);
        assert!(schema_allows_null(field(&stats, "top")), "{stats}");
        assert!(schema_allows_null(field(&stats, "metrics")), "{stats}");
        assert!(schema_allows_null(field(&stats, "after")), "{stats}");
        assert!(schema_allows_null(field(&stats, "before")), "{stats}");
        let status = schema_of::<GetSyncStatusParams>();
        assert_eq!(status["type"], "object", "{status}");
        let counts = schema_of::<Counts>();
        assert!(counts["properties"].get("in").is_some(), "{counts}");
        assert!(counts["properties"].get("incoming").is_none(), "{counts}");
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn any_list_chats_limit_is_at_most_200(value in spread_u64()) {
            let params = parse::<ListChatsParams>(&format!(r#"{{"limit":{value}}}"#));
            prop_assert_eq!(params.limit, expected_bound(value, 1, 200));
            prop_assert!(!params.include_archived);
            prop_assert_eq!(params.sort, ChatSort::LastMessage);
        }

        #[test]
        fn any_chat_message_limit_is_at_most_200(value in spread_u64()) {
            let params = parse::<GetChatMessagesParams>(&format!(
                r#"{{"chat":1,"limit":{value}}}"#
            ));
            prop_assert_eq!(params.limit, expected_bound(value, 1, 200));
            prop_assert_eq!(params.chat, ChatRef::Id(1));
            prop_assert_eq!(params.order, MessageOrder::Asc);
        }

        #[test]
        fn any_search_limit_is_at_most_100(value in spread_u64()) {
            let params = parse::<SearchMessagesParams>(&format!(
                r#"{{"query":"q","limit":{value}}}"#
            ));
            prop_assert_eq!(params.limit, expected_bound(value, 1, 100));
            prop_assert_eq!(params.rank, Rank::Relevance);
            prop_assert_eq!(params.query, "q");
        }

        #[test]
        fn any_context_before_is_at_most_50(value in spread_u64()) {
            let params = parse::<GetMessageContextParams>(&format!(
                r#"{{"message_id":9,"before":{value}}}"#
            ));
            prop_assert_eq!(params.before, expected_bound(value, 0, 50));
            prop_assert_eq!(params.after, 5);
        }

        #[test]
        fn any_context_after_is_at_most_50(value in spread_u64()) {
            let params = parse::<GetMessageContextParams>(&format!(
                r#"{{"message_id":9,"after":{value}}}"#
            ));
            prop_assert_eq!(params.after, expected_bound(value, 0, 50));
            prop_assert_eq!(params.before, 5);
        }

        #[test]
        fn any_contact_limit_is_at_most_200(value in spread_u64()) {
            let params = parse::<ListContactsParams>(&format!(r#"{{"limit":{value}}}"#));
            prop_assert_eq!(params.limit, expected_bound(value, 1, 200));
            prop_assert_eq!(params.query, None);
        }

        #[test]
        fn any_stats_top_is_at_most_50(value in spread_u64()) {
            let params = parse::<GetStatsParams>(&format!(r#"{{"top":{value}}}"#));
            prop_assert_eq!(params.top, expected_bound(value, 1, 50));
            prop_assert_eq!(params.metrics.len(), 6);
            prop_assert_eq!(params.group_by, None);
        }
    }
}
