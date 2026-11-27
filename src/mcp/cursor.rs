//! Opaque pagination cursors, `v1.<order>.<key>.<id>`.
//!
//! `order` is the sort that produced the page: `asc`, `desc`, `relevance`,
//! `date`, `last_message`, `name`, `count`, or `contact`. For messages, search,
//! and chats, `key` may contain dots and `id` is the text after the last dot.
//! A chat with no last-message time uses the key `none`. Relevance keys are the
//! shortest decimal that parses back to the same `f64` bits. A contact cursor is
//! exactly four segments, `v1.contact.<name>.<jid>`, with `%` and `.` written as
//! `%25` and `%2E`. Which chat or filter set produced a cursor is not stored; a
//! different order or version is rejected.

use std::fmt;

use crate::index::query::{chats, contacts, messages, search};

/// Why a cursor string was rejected.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The version segment is not `v1`.
    Version,
    /// The order segment is not the order of this query.
    Order,
    /// The string is not `v1.<order>.<key>.<id>`, or a field does not parse.
    Format,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Version | Self::Order | Self::Format) = self;
        f.write_str("Cursor is not valid for this query. Repeat the call without cursor.")
    }
}

impl std::error::Error for Error {}

const VERSION: &str = "v1";
/// Sort key of a chat whose last message time is missing.
const MISSING_TS: &str = "none";

struct Fields<'a> {
    order: &'a str,
    key: &'a str,
    id: &'a str,
}

/// `v1.<order>.<key>.<id>`. `key` may contain dots; `id` is the text after the last dot.
fn fields(raw: &str) -> Result<Fields<'_>, Error> {
    let Some((version, rest)) = raw.split_once('.') else {
        return Err(Error::Format);
    };
    let Some((order, rest)) = rest.split_once('.') else {
        return Err(Error::Format);
    };
    let Some((key, id)) = rest.rsplit_once('.') else {
        return Err(Error::Format);
    };
    if version != VERSION {
        return Err(Error::Version);
    }
    Ok(Fields { order, key, id })
}

fn parse_i64(raw: &str) -> Result<i64, Error> {
    raw.parse().map_err(|_| Error::Format)
}

fn parse_rank(raw: &str) -> Result<f64, Error> {
    let rank: f64 = raw.parse().map_err(|_| Error::Format)?;
    if rank.is_finite() {
        Ok(rank)
    } else {
        Err(Error::Format)
    }
}

fn message_order(order: messages::Order) -> &'static str {
    match order {
        messages::Order::Asc => "asc",
        messages::Order::Desc => "desc",
    }
}

/// Encode a message-page position.
pub fn encode_message(key: &messages::Key) -> String {
    format!(
        "{VERSION}.{}.{}.{}",
        message_order(key.order),
        key.ts,
        key.id
    )
}

/// Parse a message-page cursor produced for `order`.
///
/// A cursor from another order, including a chat or search cursor, is [`Error::Order`].
pub fn parse_message(raw: &str, order: messages::Order) -> Result<messages::Key, Error> {
    let parsed = fields(raw)?;
    if parsed.order != message_order(order) {
        return Err(Error::Order);
    }
    Ok(messages::Key {
        order,
        ts: parse_i64(parsed.key)?,
        id: parse_i64(parsed.id)?,
    })
}

/// Encode a search-page position.
///
/// A relevance score uses the shortest decimal that parses back to the same bits.
pub fn encode_search(key: &search::Key) -> String {
    match key {
        search::Key::Relevance { rank, id } => format!("{VERSION}.relevance.{rank}.{id}"),
        search::Key::Date { ts, id } => format!("{VERSION}.date.{ts}.{id}"),
    }
}

/// Parse a search-page cursor produced for `rank`.
///
/// A cursor from another rank, including a message or chat cursor, is [`Error::Order`].
pub fn parse_search(raw: &str, rank: search::Rank) -> Result<search::Key, Error> {
    let parsed = fields(raw)?;
    match rank {
        search::Rank::Relevance => {
            if parsed.order != "relevance" {
                return Err(Error::Order);
            }
            Ok(search::Key::Relevance {
                rank: parse_rank(parsed.key)?,
                id: parse_i64(parsed.id)?,
            })
        }
        search::Rank::Date => {
            if parsed.order != "date" {
                return Err(Error::Order);
            }
            Ok(search::Key::Date {
                ts: parse_i64(parsed.key)?,
                id: parse_i64(parsed.id)?,
            })
        }
    }
}

fn chat_order(sort: chats::Sort) -> &'static str {
    match sort {
        chats::Sort::LastMessage => "last_message",
        chats::Sort::Name => "name",
        chats::Sort::Count => "count",
    }
}

/// Encode a chat-page position.
///
/// A chat with no last-message time uses the key `none`.
pub fn encode_chat(key: &chats::Key) -> String {
    match key {
        chats::Key::LastMessage { ts: Some(ts), id } => {
            format!("{VERSION}.last_message.{ts}.{id}")
        }
        chats::Key::LastMessage { ts: None, id } => {
            format!("{VERSION}.last_message.{MISSING_TS}.{id}")
        }
        chats::Key::Name { name, id } => format!("{VERSION}.name.{name}.{id}"),
        chats::Key::Count { count, id } => format!("{VERSION}.count.{count}.{id}"),
    }
}

/// Parse a chat-page cursor produced for `sort`.
///
/// A cursor from another sort, including a message or search cursor, is [`Error::Order`].
pub fn parse_chat(raw: &str, sort: chats::Sort) -> Result<chats::Key, Error> {
    let parsed = fields(raw)?;
    if parsed.order != chat_order(sort) {
        return Err(Error::Order);
    }
    let id = parse_i64(parsed.id)?;
    match sort {
        chats::Sort::LastMessage => {
            let ts = if parsed.key == MISSING_TS {
                None
            } else {
                Some(parse_i64(parsed.key)?)
            };
            Ok(chats::Key::LastMessage { ts, id })
        }
        chats::Sort::Name => Ok(chats::Key::Name {
            name: parsed.key.to_string(),
            id,
        }),
        chats::Sort::Count => Ok(chats::Key::Count {
            count: parse_i64(parsed.key)?,
            id,
        }),
    }
}

const CONTACT_ORDER: &str = "contact";

/// Encode a contact-page position.
///
/// `%` becomes `%25` and `.` becomes `%2E`. Nothing else is escaped, so the
/// cursor is exactly four dot-separated segments.
pub fn encode_contact(key: &contacts::Key) -> String {
    format!(
        "{VERSION}.{CONTACT_ORDER}.{}.{}",
        escape_field(&key.name),
        escape_field(&key.jid)
    )
}

/// Parse a contact-page cursor, `v1.contact.<name>.<jid>`.
///
/// Version is checked before the order token. An empty name is kept. An empty
/// jid, a bad percent escape, or a segment count other than four is [`Error::Format`].
pub fn parse_contact(raw: &str) -> Result<contacts::Key, Error> {
    let segments: Vec<&str> = raw.split('.').collect();
    let [version, order, name, jid] = segments.as_slice() else {
        return Err(Error::Format);
    };
    if *version != VERSION {
        return Err(Error::Version);
    }
    if *order != CONTACT_ORDER {
        return Err(Error::Order);
    }
    let name = unescape_field(name)?;
    let jid = unescape_field(jid)?;
    if jid.is_empty() {
        return Err(Error::Format);
    }
    Ok(contacts::Key { name, jid })
}

fn escape_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '.' => out.push_str("%2E"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(raw: &str) -> Result<String, Error> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            out.push(bytes[index]);
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return Err(Error::Format);
        }
        let hi = hex_value(bytes[index + 1])?;
        let lo = hex_value(bytes[index + 2])?;
        out.push((hi << 4) | lo);
        index += 3;
    }
    String::from_utf8(out).map_err(|_| Error::Format)
}

fn hex_value(byte: u8) -> Result<u8, Error> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(Error::Format),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CONTRACT: &str = "Cursor is not valid for this query. Repeat the call without cursor.";

    fn assert_contract(err: Error) {
        assert_eq!(err.to_string(), CONTRACT);
    }

    fn assert_relevance_round_trip(rank: f64, id: i64) {
        assert!(rank.is_finite(), "{rank}");
        let key = search::Key::Relevance { rank, id };
        let expected_key = format!("{rank}");
        let expected = format!("v1.relevance.{expected_key}.{id}");
        assert_eq!(encode_search(&key), expected, "bits {:x}", rank.to_bits());
        let parsed = parse_search(&expected, search::Rank::Relevance).unwrap();
        let search::Key::Relevance {
            rank: got,
            id: got_id,
        } = parsed
        else {
            panic!("expected a relevance key, got {parsed:?}");
        };
        assert_eq!(got_id, id);
        assert_eq!(got.to_bits(), rank.to_bits(), "parsed {expected}");
    }

    #[test]
    fn rejected_cursors_use_the_contract_text() {
        let version = parse_message("v2.asc.1.2", messages::Order::Asc).unwrap_err();
        assert_eq!(version, Error::Version);
        assert_contract(version);

        let order = parse_message("v1.desc.1.2", messages::Order::Asc).unwrap_err();
        assert_eq!(order, Error::Order);
        assert_contract(order);

        let malformed = parse_message("v1.asc.1.x", messages::Order::Asc).unwrap_err();
        assert_eq!(malformed, Error::Format);
        assert_contract(malformed);
    }

    #[test]
    fn version_token_is_exactly_v1() {
        for raw in ["V1.asc.1.2", "v01.asc.1.2", "v.asc.1.2", "version.asc.1.2"] {
            assert_eq!(
                parse_message(raw, messages::Order::Asc).unwrap_err(),
                Error::Version,
                "{raw}"
            );
        }
    }

    #[test]
    fn relevance_scores_round_trip_negative_tiny_and_integral_bits() {
        let scores = [
            -0.0,
            -1.0,
            -1.5,
            -12.25,
            0.0,
            1.0,
            42.0,
            -2.0,
            1.5e-10,
            -3.25e-20,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::MAX,
            f64::MIN,
        ];
        for rank in scores {
            assert_relevance_round_trip(rank, 7);
        }
    }

    #[test]
    fn non_finite_relevance_keys_are_rejected() {
        for key in [
            "NaN",
            "nan",
            "+nan",
            "-nan",
            "inf",
            "infinity",
            "+inf",
            "+infinity",
            "-inf",
            "-infinity",
            "1e999",
        ] {
            let raw = format!("v1.relevance.{key}.1");
            assert_eq!(
                parse_search(&raw, search::Rank::Relevance).unwrap_err(),
                Error::Format,
                "{raw}"
            );
        }
    }

    #[test]
    fn integer_edges_round_trip() {
        for n in [i64::MIN, -1, 0, 1, i64::MAX] {
            let message = messages::Key {
                order: messages::Order::Desc,
                ts: n,
                id: n,
            };
            let expected = format!("v1.desc.{n}.{n}");
            assert_eq!(encode_message(&message), expected);
            assert_eq!(
                parse_message(&expected, messages::Order::Desc).unwrap(),
                message
            );

            let dated = search::Key::Date { ts: n, id: n };
            let expected = format!("v1.date.{n}.{n}");
            assert_eq!(encode_search(&dated), expected);
            assert_eq!(parse_search(&expected, search::Rank::Date).unwrap(), dated);

            let count = chats::Key::Count { count: n, id: n };
            let expected = format!("v1.count.{n}.{n}");
            assert_eq!(encode_chat(&count), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::Count).unwrap(), count);

            let recent = chats::Key::LastMessage { ts: Some(n), id: n };
            let expected = format!("v1.last_message.{n}.{n}");
            assert_eq!(encode_chat(&recent), expected);
            assert_eq!(
                parse_chat(&expected, chats::Sort::LastMessage).unwrap(),
                recent
            );
        }
    }

    #[test]
    fn chat_name_with_dots_round_trips() {
        let key = chats::Key::Name {
            name: "Ana.Gómez".to_string(),
            id: 12,
        };
        let expected = "v1.name.Ana.Gómez.12";
        assert_eq!(encode_chat(&key), expected);
        assert_eq!(parse_chat(expected, chats::Sort::Name).unwrap(), key);
    }

    #[test]
    fn missing_last_message_time_uses_none() {
        let key = chats::Key::LastMessage { ts: None, id: 4 };
        let expected = "v1.last_message.none.4";
        assert_eq!(encode_chat(&key), expected);
        assert_eq!(parse_chat(expected, chats::Sort::LastMessage).unwrap(), key);
        assert_eq!(
            parse_chat("v1.last_message.None.4", chats::Sort::LastMessage).unwrap_err(),
            Error::Format
        );
    }

    #[test]
    fn unknown_order_is_rejected() {
        assert_eq!(
            parse_message("v1.sideways.1.2", messages::Order::Asc).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_search("v1.sideways.1.2", search::Rank::Date).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_chat("v1.sideways.1.2", chats::Sort::Count).unwrap_err(),
            Error::Order
        );
    }

    #[test]
    fn empty_key_or_id_is_rejected() {
        assert_eq!(
            parse_message("v1.asc..2", messages::Order::Asc).unwrap_err(),
            Error::Format
        );
        assert_eq!(
            parse_message("v1.asc.1.", messages::Order::Asc).unwrap_err(),
            Error::Format
        );
        assert_eq!(
            parse_message("v1.asc.1. 2", messages::Order::Asc).unwrap_err(),
            Error::Format
        );
    }

    /// Percent-escape `%` and `.` the way the contact cursor spec does.
    fn spec_escape(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            match ch {
                '%' => out.push_str("%25"),
                '.' => out.push_str("%2E"),
                other => out.push(other),
            }
        }
        out
    }

    #[test]
    fn dotted_jid_is_percent_escaped() {
        let key = contacts::Key {
            name: "Ana".to_string(),
            jid: "1.2@s.whatsapp.net".to_string(),
        };
        let expected = "v1.contact.Ana.1%2E2@s%2Ewhatsapp%2Enet";
        assert_eq!(encode_contact(&key), expected);
        assert_eq!(parse_contact(expected).unwrap(), key);
    }

    #[test]
    fn empty_contact_name_round_trips() {
        let key = contacts::Key {
            name: String::new(),
            jid: "a.b".to_string(),
        };
        let expected = "v1.contact..a%2Eb";
        assert_eq!(encode_contact(&key), expected);
        assert_eq!(parse_contact(expected).unwrap(), key);
    }

    #[test]
    fn percent_and_unicode_contact_fields_round_trip() {
        let key = contacts::Key {
            name: "100% Jos\u{00e9}".to_string(),
            jid: "a%b".to_string(),
        };
        let expected = "v1.contact.100%25 Jos\u{00e9}.a%25b";
        assert_eq!(encode_contact(&key), expected);
        assert_eq!(parse_contact(expected).unwrap(), key);
    }

    #[test]
    fn contact_and_other_cursors_reject_each_other() {
        assert_eq!(parse_contact("v1.name.X.5").unwrap_err(), Error::Order);
        assert_eq!(parse_contact("v1.asc.1.2").unwrap_err(), Error::Order);
        assert_eq!(parse_contact("v1.desc.9.8").unwrap_err(), Error::Order);
        assert_eq!(parse_contact("v1.date.3.4").unwrap_err(), Error::Order);
        assert_eq!(parse_contact("v1.relevance.1.2").unwrap_err(), Error::Order);
        assert_eq!(parse_contact("v1.count.6.7").unwrap_err(), Error::Order);
        assert_eq!(
            parse_contact("v1.last_message.6.7").unwrap_err(),
            Error::Order
        );

        let contact = "v1.contact.Ana.1%2E2@s%2Ewhatsapp%2Enet";
        assert_eq!(
            parse_message(contact, messages::Order::Asc).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_message(contact, messages::Order::Desc).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_search(contact, search::Rank::Relevance).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_search(contact, search::Rank::Date).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_chat(contact, chats::Sort::Name).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_chat(contact, chats::Sort::Count).unwrap_err(),
            Error::Order
        );
        assert_eq!(
            parse_chat(contact, chats::Sort::LastMessage).unwrap_err(),
            Error::Order
        );
    }

    #[test]
    fn contact_version_is_checked_before_order() {
        assert_eq!(
            parse_contact("v2.contact.Ana.jid").unwrap_err(),
            Error::Version
        );
        assert_eq!(
            parse_contact("v0.contact.Ana.jid").unwrap_err(),
            Error::Version
        );
        assert_eq!(
            parse_contact("V1.contact.Ana.jid").unwrap_err(),
            Error::Version
        );
        assert_eq!(parse_contact("v2.name.X.5").unwrap_err(), Error::Version);
    }

    #[test]
    fn bad_contact_escapes_are_rejected() {
        for field in ["%2", "%ZZ", "%", "%C3"] {
            let in_name = format!("v1.contact.{field}.jid");
            assert_eq!(
                parse_contact(&in_name).unwrap_err(),
                Error::Format,
                "{in_name}"
            );
            let in_jid = format!("v1.contact.Ana.{field}");
            assert_eq!(
                parse_contact(&in_jid).unwrap_err(),
                Error::Format,
                "{in_jid}"
            );
        }
    }

    #[test]
    fn contact_segment_count_and_empty_jid_are_rejected() {
        assert_eq!(parse_contact("v1.contact.only").unwrap_err(), Error::Format);
        assert_eq!(
            parse_contact("v1.contact.a.b.c").unwrap_err(),
            Error::Format
        );
        assert_eq!(parse_contact("v2.contact.only").unwrap_err(), Error::Format);
        assert_eq!(
            parse_contact("v2.contact.a.b.c").unwrap_err(),
            Error::Format
        );
        assert_eq!(parse_contact("v1.contact.Ana.").unwrap_err(), Error::Format);
        assert_eq!(parse_contact("v1.contact..").unwrap_err(), Error::Format);
    }

    #[test]
    fn trailing_integer_garbage_is_rejected() {
        for raw in ["v1.asc.1x.2", "v1.asc.1.2x", "v1.asc.1.2.3", "v1.asc.1.0x2"] {
            assert_eq!(
                parse_message(raw, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{raw}"
            );
        }
        for raw in [
            "v1.date.1x.2",
            "v1.date.1.2x",
            "v1.date.1.2.3",
            "v1.date.1.0x2",
            "v1.relevance.1x.2",
            "v1.relevance.1.2x",
            "v1.relevance.1.0x2",
        ] {
            let rank = if raw.contains("relevance") {
                search::Rank::Relevance
            } else {
                search::Rank::Date
            };
            assert_eq!(parse_search(raw, rank).unwrap_err(), Error::Format, "{raw}");
        }
        for raw in [
            "v1.count.1x.2",
            "v1.count.1.2x",
            "v1.count.1.2.3",
            "v1.count.1.0x2",
        ] {
            assert_eq!(
                parse_chat(raw, chats::Sort::Count).unwrap_err(),
                Error::Format,
                "{raw}"
            );
        }
        for raw in [
            "v1.last_message.1x.2",
            "v1.last_message.1.2x",
            "v1.last_message.1.2.3",
            "v1.last_message.1.0x2",
        ] {
            assert_eq!(
                parse_chat(raw, chats::Sort::LastMessage).unwrap_err(),
                Error::Format,
                "{raw}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn message_cursors_round_trip(ts in any::<i64>(), id in any::<i64>(), desc in any::<bool>()) {
            let order = if desc {
                messages::Order::Desc
            } else {
                messages::Order::Asc
            };
            let token = if desc { "desc" } else { "asc" };
            let key = messages::Key { order, ts, id };
            let expected = format!("v1.{token}.{ts}.{id}");
            assert_eq!(encode_message(&key), expected);
            assert_eq!(parse_message(&expected, order).unwrap(), key);
        }

        #[test]
        fn search_date_cursors_round_trip(ts in any::<i64>(), id in any::<i64>()) {
            let key = search::Key::Date { ts, id };
            let expected = format!("v1.date.{ts}.{id}");
            assert_eq!(encode_search(&key), expected);
            assert_eq!(parse_search(&expected, search::Rank::Date).unwrap(), key);
        }

        #[test]
        fn relevance_cursors_keep_finite_bits(
            bits in any::<u64>().prop_filter("finite", |bits| f64::from_bits(*bits).is_finite()),
            id in any::<i64>(),
        ) {
            assert_relevance_round_trip(f64::from_bits(bits), id);
        }

        #[test]
        fn count_cursors_round_trip(count in any::<i64>(), id in any::<i64>()) {
            let key = chats::Key::Count { count, id };
            let expected = format!("v1.count.{count}.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::Count).unwrap(), key);
        }

        #[test]
        fn last_message_cursors_round_trip(ts in any::<i64>(), id in any::<i64>()) {
            let key = chats::Key::LastMessage { ts: Some(ts), id };
            let expected = format!("v1.last_message.{ts}.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::LastMessage).unwrap(), key);
        }

        #[test]
        fn missing_last_message_cursors_round_trip(id in any::<i64>()) {
            let key = chats::Key::LastMessage { ts: None, id };
            let expected = format!("v1.last_message.none.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::LastMessage).unwrap(), key);
        }

        #[test]
        fn chat_names_round_trip(name in any::<String>(), id in any::<i64>()) {
            let key = chats::Key::Name {
                name: name.clone(),
                id,
            };
            let expected = format!("v1.name.{name}.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::Name).unwrap(), key);
        }

        #[test]
        fn dotted_chat_names_round_trip(
            left in any::<String>(),
            right in any::<String>(),
            id in any::<i64>(),
        ) {
            let name = format!("{left}.{right}");
            let key = chats::Key::Name {
                name: name.clone(),
                id,
            };
            let expected = format!("v1.name.{name}.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::Name).unwrap(), key);
        }

        #[test]
        fn chat_name_containing_its_id_round_trips(name in any::<String>(), id in any::<i64>()) {
            let name = format!("{name}.{id}");
            let key = chats::Key::Name {
                name: name.clone(),
                id,
            };
            let expected = format!("v1.name.{name}.{id}");
            assert_eq!(encode_chat(&key), expected);
            assert_eq!(parse_chat(&expected, chats::Sort::Name).unwrap(), key);
        }

        #[test]
        fn wrong_version_is_rejected(
            major in prop_oneof![Just(0u32), 2u32..64],
            ts in any::<i64>(),
            id in any::<i64>(),
        ) {
            let message = format!("v{major}.asc.{ts}.{id}");
            assert_eq!(
                parse_message(&message, messages::Order::Asc).unwrap_err(),
                Error::Version
            );
            let search = format!("v{major}.date.{ts}.{id}");
            assert_eq!(
                parse_search(&search, search::Rank::Date).unwrap_err(),
                Error::Version
            );
            let chat = format!("v{major}.count.{ts}.{id}");
            assert_eq!(
                parse_chat(&chat, chats::Sort::Count).unwrap_err(),
                Error::Version
            );
        }

        #[test]
        fn message_order_mismatch_is_rejected(ts in any::<i64>(), id in any::<i64>()) {
            let desc = format!("v1.desc.{ts}.{id}");
            assert_eq!(
                parse_message(&desc, messages::Order::Asc).unwrap_err(),
                Error::Order
            );
            let asc = format!("v1.asc.{ts}.{id}");
            assert_eq!(
                parse_message(&asc, messages::Order::Desc).unwrap_err(),
                Error::Order
            );
        }

        #[test]
        fn search_rank_mismatch_is_rejected(
            bits in any::<u64>().prop_filter("finite", |bits| f64::from_bits(*bits).is_finite()),
            ts in any::<i64>(),
            id in any::<i64>(),
        ) {
            let rank = f64::from_bits(bits);
            let relevance = format!("v1.relevance.{rank}.{id}");
            assert_eq!(
                parse_search(&relevance, search::Rank::Date).unwrap_err(),
                Error::Order
            );
            let date = format!("v1.date.{ts}.{id}");
            assert_eq!(
                parse_search(&date, search::Rank::Relevance).unwrap_err(),
                Error::Order
            );
        }

        #[test]
        fn chat_sort_mismatch_is_rejected(n in any::<i64>(), id in any::<i64>()) {
            let cases = [
                (format!("v1.last_message.{n}.{id}"), chats::Sort::Name),
                (format!("v1.last_message.{n}.{id}"), chats::Sort::Count),
                (format!("v1.name.{n}.{id}"), chats::Sort::LastMessage),
                (format!("v1.name.{n}.{id}"), chats::Sort::Count),
                (format!("v1.count.{n}.{id}"), chats::Sort::LastMessage),
                (format!("v1.count.{n}.{id}"), chats::Sort::Name),
                (format!("v1.last_message.none.{id}"), chats::Sort::Count),
            ];
            for (raw, sort) in cases {
                assert_eq!(parse_chat(&raw, sort).unwrap_err(), Error::Order, "{raw}");
            }
        }

        #[test]
        fn cursor_from_another_query_is_an_order_mismatch(ts in any::<i64>(), id in any::<i64>()) {
            let message = format!("v1.asc.{ts}.{id}");
            assert_eq!(
                parse_search(&message, search::Rank::Date).unwrap_err(),
                Error::Order
            );
            assert_eq!(
                parse_chat(&message, chats::Sort::Count).unwrap_err(),
                Error::Order
            );

            let dated = format!("v1.date.{ts}.{id}");
            assert_eq!(
                parse_message(&dated, messages::Order::Asc).unwrap_err(),
                Error::Order
            );
            assert_eq!(
                parse_chat(&dated, chats::Sort::LastMessage).unwrap_err(),
                Error::Order
            );

            let chat = format!("v1.count.{ts}.{id}");
            assert_eq!(
                parse_message(&chat, messages::Order::Desc).unwrap_err(),
                Error::Order
            );
            assert_eq!(
                parse_search(&chat, search::Rank::Relevance).unwrap_err(),
                Error::Order
            );
        }

        #[test]
        fn non_integer_id_is_rejected(ts in any::<i64>(), junk in "[A-Za-z_]{1,6}") {
            let raw = format!("v1.asc.{ts}.{junk}");
            assert_eq!(
                parse_message(&raw, messages::Order::Asc).unwrap_err(),
                Error::Format
            );
        }

        #[test]
        fn non_integer_message_key_is_rejected(id in any::<i64>(), junk in "[A-Za-z_]{1,6}") {
            let raw = format!("v1.asc.{junk}.{id}");
            assert_eq!(
                parse_message(&raw, messages::Order::Asc).unwrap_err(),
                Error::Format
            );
        }

        #[test]
        fn too_few_fields_are_rejected(body in "[A-Za-z0-9]{0,12}") {
            assert_eq!(
                parse_message(&body, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{body}"
            );
            let one_dot = format!("v1.{body}");
            assert_eq!(
                parse_message(&one_dot, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{one_dot}"
            );
            let two_fields = format!("v1.asc.{body}");
            assert_eq!(
                parse_message(&two_fields, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{two_fields}"
            );
        }

        #[test]
        fn contact_cursors_round_trip(
            name in any::<String>(),
            jid in any::<String>().prop_filter("non-empty", |jid| !jid.is_empty()),
        ) {
            let key = contacts::Key {
                name: name.clone(),
                jid: jid.clone(),
            };
            let expected = format!("v1.contact.{}.{}", spec_escape(&name), spec_escape(&jid));
            assert_eq!(encode_contact(&key), expected);
            assert_eq!(parse_contact(&expected).unwrap(), key);
        }

        #[test]
        fn contact_wrong_version_is_rejected(
            major in prop_oneof![Just(0u32), 2u32..64],
            name in "[A-Za-z]{0,8}",
            jid in "[A-Za-z0-9]{1,8}",
        ) {
            let raw = format!("v{major}.contact.{name}.{jid}");
            assert_eq!(parse_contact(&raw).unwrap_err(), Error::Version);
        }

        #[test]
        fn digits_with_a_junk_suffix_are_rejected(
            n in any::<i64>(),
            id in any::<i64>(),
            junk in "[A-Za-z_][A-Za-z0-9_]{0,5}",
        ) {
            let message_key = format!("v1.asc.{n}{junk}.{id}");
            assert_eq!(
                parse_message(&message_key, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{message_key}"
            );
            let message_id = format!("v1.asc.{n}.{id}{junk}");
            assert_eq!(
                parse_message(&message_id, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{message_id}"
            );
            let message_extra = format!("v1.asc.{n}.{id}.1");
            assert_eq!(
                parse_message(&message_extra, messages::Order::Asc).unwrap_err(),
                Error::Format,
                "{message_extra}"
            );

            let date_key = format!("v1.date.{n}{junk}.{id}");
            assert_eq!(
                parse_search(&date_key, search::Rank::Date).unwrap_err(),
                Error::Format,
                "{date_key}"
            );
            let date_id = format!("v1.date.{n}.{id}{junk}");
            assert_eq!(
                parse_search(&date_id, search::Rank::Date).unwrap_err(),
                Error::Format,
                "{date_id}"
            );
            let date_extra = format!("v1.date.{n}.{id}.1");
            assert_eq!(
                parse_search(&date_extra, search::Rank::Date).unwrap_err(),
                Error::Format,
                "{date_extra}"
            );

            let relevance_id = format!("v1.relevance.{n}.{id}{junk}");
            assert_eq!(
                parse_search(&relevance_id, search::Rank::Relevance).unwrap_err(),
                Error::Format,
                "{relevance_id}"
            );

            let count_key = format!("v1.count.{n}{junk}.{id}");
            assert_eq!(
                parse_chat(&count_key, chats::Sort::Count).unwrap_err(),
                Error::Format,
                "{count_key}"
            );
            let count_id = format!("v1.count.{n}.{id}{junk}");
            assert_eq!(
                parse_chat(&count_id, chats::Sort::Count).unwrap_err(),
                Error::Format,
                "{count_id}"
            );
            let count_extra = format!("v1.count.{n}.{id}.1");
            assert_eq!(
                parse_chat(&count_extra, chats::Sort::Count).unwrap_err(),
                Error::Format,
                "{count_extra}"
            );

            let recent_key = format!("v1.last_message.{n}{junk}.{id}");
            assert_eq!(
                parse_chat(&recent_key, chats::Sort::LastMessage).unwrap_err(),
                Error::Format,
                "{recent_key}"
            );
            let recent_id = format!("v1.last_message.{n}.{id}{junk}");
            assert_eq!(
                parse_chat(&recent_id, chats::Sort::LastMessage).unwrap_err(),
                Error::Format,
                "{recent_id}"
            );
            let recent_extra = format!("v1.last_message.{n}.{id}.1");
            assert_eq!(
                parse_chat(&recent_extra, chats::Sort::LastMessage).unwrap_err(),
                Error::Format,
                "{recent_extra}"
            );
        }
    }
}
