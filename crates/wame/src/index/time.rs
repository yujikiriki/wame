//! Cocoa timestamps and ISO 8601 with the local offset (FR-025, research.md R10).

use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime, Time, UtcOffset};

/// Seconds from the Unix epoch (1970-01-01) to the Cocoa epoch (2001-01-01), both UTC.
const COCOA_UNIX_OFFSET: i64 = 978_307_200;

/// Hours of slack around UTC midnight when searching for a local day.
const LOCAL_DAY_WINDOW_SECS: i64 = 26 * 3600;

/// `ZMESSAGEDATE` (seconds since 2001-01-01 UTC) to Unix seconds.
///
/// The fractional part is truncated toward zero after adding the Cocoa epoch offset.
/// NaN is not a stored Cocoa time: SQLite turns NaN into NULL.
pub fn cocoa_to_unix(cocoa_seconds: f64) -> i64 {
    (cocoa_seconds + COCOA_UNIX_OFFSET as f64) as i64
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SS±HH:MM` (numeric offset, including `+00:00`).
///
/// `UtcOffset::local_offset_at` is evaluated at `ts`. `IndeterminateOffset` formats as UTC and
/// logs a warning. Returns an error when the local datetime is outside the representable range
/// or the local offset has a nonzero seconds component.
pub fn to_iso(ts: i64) -> Result<String, time::Error> {
    let utc = OffsetDateTime::from_unix_timestamp(ts)?;
    let offset = match UtcOffset::local_offset_at(utc) {
        Ok(offset) => offset,
        Err(_) => {
            warn_indeterminate(utc);
            UtcOffset::UTC
        }
    };
    let Some(local) = utc.checked_to_offset(offset) else {
        return Err(time::error::Format::InvalidComponent("offset").into());
    };
    format_iso(local)
}

/// `YYYY-MM-DD` at local midnight, or a full ISO 8601 timestamp, as Unix seconds.
///
/// A date whose local midnight does not exist maps to the first instant of that day.
pub fn parse(input: &str) -> Result<i64, time::Error> {
    if is_calendar_date(input) {
        let date = Date::parse(input, &Iso8601::DATE)?;
        return Ok(local_midnight_unix(date));
    }
    parse_timestamp(input)
}

fn warn_indeterminate(instant: OffsetDateTime) {
    tracing::warn!(
        unix_timestamp = instant.unix_timestamp(),
        "local UTC offset is indeterminate; using UTC"
    );
}

fn offset_at(instant: OffsetDateTime) -> UtcOffset {
    UtcOffset::local_offset_at(instant).unwrap_or(UtcOffset::UTC)
}

fn civil_date(ts: i64) -> Option<Date> {
    let utc = OffsetDateTime::from_unix_timestamp(ts).ok()?;
    utc.checked_to_offset(offset_at(utc))
        .map(|local| local.date())
}

/// Unix seconds of the first instant whose local calendar date is `date`.
fn local_midnight_unix(date: Date) -> i64 {
    let anchor = date.with_time(Time::MIDNIGHT).assume_utc();
    if UtcOffset::local_offset_at(anchor).is_err() {
        warn_indeterminate(anchor);
    }
    let anchor_ts = anchor.unix_timestamp();
    let min_ts = Date::MIN
        .with_time(Time::MIDNIGHT)
        .assume_utc()
        .unix_timestamp();
    let max_ts = Date::MAX.with_time(Time::MAX).assume_utc().unix_timestamp();
    let mut lo = (anchor_ts - LOCAL_DAY_WINDOW_SECS).max(min_ts);
    let mut hi = (anchor_ts + LOCAL_DAY_WINDOW_SECS).min(max_ts);

    let mut steps = 0;
    while civil_date(lo).is_none_or(|found| found >= date) && lo > min_ts && steps < 48 {
        lo = (lo - 3600).max(min_ts);
        steps += 1;
    }
    steps = 0;
    while civil_date(hi).is_none_or(|found| found < date) && hi < max_ts && steps < 48 {
        hi = (hi + 3600).min(max_ts);
        steps += 1;
    }

    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if civil_date(mid).is_some_and(|found| found >= date) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

fn format_iso(local: OffsetDateTime) -> Result<String, time::Error> {
    let year = local.year();
    if !(0..=9999).contains(&year) {
        return Err(time::error::Format::InvalidComponent("year").into());
    }
    if local.offset().seconds_past_minute() != 0 {
        return Err(time::error::Format::InvalidComponent("offset_second").into());
    }
    Ok(format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}",
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute(),
        local.second(),
        format_offset(local.offset()),
    ))
}

fn format_offset(offset: UtcOffset) -> String {
    let sign = if offset.is_negative() { '-' } else { '+' };
    format!(
        "{sign}{:02}:{:02}",
        offset.whole_hours().unsigned_abs(),
        offset.minutes_past_hour().unsigned_abs(),
    )
}

fn is_calendar_date(input: &str) -> bool {
    let bytes = input.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_timestamp(input: &str) -> Result<i64, time::Error> {
    OffsetDateTime::parse(input, &Rfc3339)
        .map(|instant| instant.unix_timestamp())
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use time::{Date, Month, OffsetDateTime, Time, UtcOffset};

    fn cocoa_epoch() -> i64 {
        OffsetDateTime::new_utc(
            Date::from_calendar_date(2001, Month::January, 1).unwrap(),
            Time::MIDNIGHT,
        )
        .unix_timestamp()
    }

    /// Truncate toward zero without using a float-to-int cast.
    fn trunc_toward_zero(value: f64) -> i64 {
        if value >= 0.0 {
            value.floor() as i64
        } else {
            value.ceil() as i64
        }
    }

    fn month(n: u8) -> Option<Month> {
        Some(match n {
            1 => Month::January,
            2 => Month::February,
            3 => Month::March,
            4 => Month::April,
            5 => Month::May,
            6 => Month::June,
            7 => Month::July,
            8 => Month::August,
            9 => Month::September,
            10 => Month::October,
            11 => Month::November,
            12 => Month::December,
            _ => return None,
        })
    }

    fn proptest_config() -> ProptestConfig {
        ProptestConfig {
            // Do not write `proptest-regressions/` into the worktree.
            failure_persistence: None,
            ..ProptestConfig::default()
        }
    }

    fn utc_noon(year: i32, month: Month, day: u8) -> i64 {
        Date::from_calendar_date(year, month, day)
            .unwrap()
            .with_time(Time::from_hms(12, 0, 0).unwrap())
            .assume_utc()
            .unix_timestamp()
    }

    fn wall_clock(offset: UtcOffset) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::January, 9)
            .unwrap()
            .with_time(Time::from_hms(23, 6, 40).unwrap())
            .assume_offset(offset)
    }

    fn iso_input(instant: OffsetDateTime, fractional_tenth: Option<u8>) -> String {
        let offset = instant.offset();
        let sign = if offset.is_negative() { '-' } else { '+' };
        let fraction = match fractional_tenth {
            Some(digit) => format!(".{digit}"),
            None => String::new(),
        };
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{sign}{:02}:{:02}",
            instant.year(),
            instant.month() as u8,
            instant.day(),
            instant.hour(),
            instant.minute(),
            instant.second(),
            fraction,
            offset.whole_hours().unsigned_abs(),
            offset.minutes_past_hour().unsigned_abs(),
        )
    }

    fn four_digit_unix_seconds() -> impl Strategy<Value = i64> {
        let start = Date::from_calendar_date(2, Month::January, 1)
            .unwrap()
            .with_time(Time::MIDNIGHT)
            .assume_utc()
            .unix_timestamp();
        let end = Date::from_calendar_date(9997, Month::December, 31)
            .unwrap()
            .with_time(Time::from_hms(23, 59, 59).unwrap())
            .assume_utc()
            .unix_timestamp();
        start..=end
    }

    fn invalid_calendar_dates() -> impl Strategy<Value = (i32, u8, u8)> {
        let bad_month = (0i32..=9999, 13u8..=99, 1u8..=28);
        let bad_day = (0i32..=9999, 1u8..=12).prop_flat_map(|(year, month_n)| {
            let last = month(month_n).unwrap().length(year);
            (Just(year), Just(month_n), last.saturating_add(1)..=99)
        });
        prop_oneof![bad_month, bad_day]
    }

    #[test]
    fn cocoa_epoch_matches_2001_01_01_and_truncates_toward_zero() {
        let epoch = cocoa_epoch();
        assert_eq!(cocoa_to_unix(0.0), epoch);
        assert_eq!(cocoa_to_unix(1.9), epoch + 1);
        assert_eq!(cocoa_to_unix(-1.9), epoch - 2);
        assert_eq!(cocoa_to_unix(-(epoch as f64) - 0.9), 0);
    }

    proptest! {
        #![proptest_config(proptest_config())]
        #[test]
        fn cocoa_offset_holds_for_fractional_seconds(
            whole in -2_000_000_000_000i64..2_000_000_000_000i64,
            millis in 0i32..1000,
        ) {
            let epoch = cocoa_epoch();
            let cocoa = whole as f64 + f64::from(millis) / 1000.0;
            let expected = trunc_toward_zero(cocoa + epoch as f64);
            prop_assert_eq!(cocoa_to_unix(cocoa), expected);
        }
    }

    #[test]
    fn format_iso_prints_numeric_offsets() {
        assert_eq!(
            format_iso(wall_clock(UtcOffset::from_hms(-5, 0, 0).unwrap())).unwrap(),
            "2026-01-09T23:06:40-05:00"
        );
        assert_eq!(
            format_iso(wall_clock(UtcOffset::UTC)).unwrap(),
            "2026-01-09T23:06:40+00:00"
        );
        assert_eq!(
            format_iso(wall_clock(UtcOffset::from_hms(5, 30, 0).unwrap())).unwrap(),
            "2026-01-09T23:06:40+05:30"
        );
    }

    #[test]
    fn iso_timestamp_with_offset_is_that_instant() {
        let expected = Date::from_calendar_date(2026, Month::March, 14)
            .unwrap()
            .with_time(Time::from_hms(21, 5, 0).unwrap())
            .assume_offset(UtcOffset::from_hms(-5, 0, 0).unwrap())
            .unix_timestamp();
        assert_eq!(parse("2026-03-14T21:05:00-05:00").unwrap(), expected);
        assert_eq!(parse("2026-03-14T21:05:00.9-05:00").unwrap(), expected);
        assert_eq!(parse("2026-03-14 21:05:00Z").unwrap(), {
            Date::from_calendar_date(2026, Month::March, 14)
                .unwrap()
                .with_time(Time::from_hms(21, 5, 0).unwrap())
                .assume_utc()
                .unix_timestamp()
        });
    }

    #[test]
    fn calendar_date_is_local_midnight() {
        let date = Date::from_calendar_date(2026, Month::March, 14).unwrap();
        let ts = parse("2026-03-14").unwrap();
        assert_eq!(civil_date(ts).unwrap(), date);
        assert_eq!(civil_date(ts - 1).unwrap(), date.previous_day().unwrap());
    }

    #[test]
    fn to_iso_uses_the_local_offset_of_that_instant() {
        for ts in [
            utc_noon(2026, Month::January, 15),
            utc_noon(2026, Month::July, 15),
        ] {
            let utc = OffsetDateTime::from_unix_timestamp(ts).unwrap();
            let result = to_iso(ts);
            match UtcOffset::local_offset_at(utc) {
                Ok(offset) if offset.seconds_past_minute() != 0 => assert!(result.is_err()),
                Ok(offset) => {
                    let iso = result.unwrap();
                    assert_eq!(&iso[iso.len() - 6..], format_offset(offset));
                }
                Err(_) => {
                    let iso = result.unwrap();
                    assert!(iso.ends_with("+00:00"), "{iso}");
                }
            }
        }
    }

    #[test]
    fn to_iso_range_edges_do_not_panic() {
        for ts in [253_402_300_799_i64, -377_705_116_800_i64] {
            match to_iso(ts) {
                Ok(text) => assert!(!text.is_empty()),
                Err(err) => assert!(!err.to_string().is_empty()),
            }
        }
    }

    proptest! {
        #![proptest_config(proptest_config())]
        #[test]
        fn calendar_dates_are_local_midnight(year in 0i32..=9999, ordinal in 1u16..=366) {
            let date = Date::from_ordinal_date(year, ordinal);
            prop_assume!(date.is_ok());
            let date = date.unwrap();
            let text = format!(
                "{:04}-{:02}-{:02}",
                date.year(),
                date.month() as u8,
                date.day(),
            );
            let ts = parse(&text).unwrap();
            prop_assert_eq!(civil_date(ts).unwrap(), date);
            prop_assert_eq!(civil_date(ts - 1).unwrap(), date.previous_day().unwrap());
        }

        #[test]
        fn full_iso_inputs_keep_their_instant(
            year in 1i32..9999,
            ordinal in 1u16..=366,
            hour in 0u8..24,
            minute in 0u8..60,
            second in 0u8..60,
            off_h in -14i8..=14,
            off_m in prop_oneof![Just(0i8), Just(15), Just(30), Just(45)],
            tenth in prop_oneof![Just(None), Just(Some(9u8))],
        ) {
            let date = Date::from_ordinal_date(year, ordinal);
            prop_assume!(date.is_ok());
            let date = date.unwrap();
            let time = Time::from_hms(hour, minute, second).unwrap();
            let minutes = if off_h < 0 { -off_m } else { off_m };
            let offset = UtcOffset::from_hms(off_h, minutes, 0).unwrap();
            let instant = date.with_time(time).assume_offset(offset);
            let text = iso_input(instant, tenth);
            prop_assert_eq!(parse(&text).unwrap(), instant.unix_timestamp());
        }

        #[test]
        fn to_iso_round_trips_with_local_offset(ts in four_digit_unix_seconds()) {
            let utc = OffsetDateTime::from_unix_timestamp(ts).unwrap();
            let result = to_iso(ts);
            match UtcOffset::local_offset_at(utc) {
                Ok(offset)
                    if offset.seconds_past_minute() != 0
                        || utc.checked_to_offset(offset).is_none() =>
                {
                    prop_assert!(result.is_err());
                }
                _ => {
                    let iso = result.unwrap();
                    prop_assert_eq!(parse(&iso).unwrap(), ts);
                    prop_assert!(!iso.ends_with('Z'), "{iso}");
                }
            }
        }

        #[test]
        fn impossible_calendar_dates_are_rejected(
            (year, month_n, day) in invalid_calendar_dates(),
        ) {
            let text = format!("{year:04}-{month_n:02}-{day:02}");
            prop_assert!(parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        for input in [
            "",
            "2026-3-14",
            "2026/03/14",
            "2026-02-31",
            "2026-13-01",
            "not-a-date",
            "2026-03-14T21:05:00",
            "2026-03-14T21:05:00-05",
            "2026-03-14T25:00:00Z",
            "1910-01-01T00:00:00-04:56:16",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
    }

    #[test]
    fn to_iso_rejects_unrepresentable_timestamps() {
        assert!(to_iso(i64::MAX).is_err());
        assert!(to_iso(i64::MIN).is_err());
    }
}
