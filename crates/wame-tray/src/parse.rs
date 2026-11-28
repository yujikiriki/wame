//! Parse `wame` stdout and stderr for the menu bar.
//!
//! These functions are pure: they do not touch the filesystem, the network, or a
//! process. [`parse_status`] reads one `status --json` object. [`classify`] maps
//! stderr onto busy, not-built, and failed outcomes. [`parse_doctor`] reads
//! `doctor` lines. [`format_age`] and [`format_count`] render the status line.

use serde::Deserialize;

/// Fields read from `wame status --json`. Extra JSON fields are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StatusSnapshot {
    pub last_sync_at: Option<String>,
    pub index_age_seconds: i64,
    pub chats: i64,
    pub messages: i64,
    pub warnings: Vec<String>,
}

/// One `doctor` check line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// A stderr outcome `classify` can decide. Not-found and unexpected stay with the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Busy,
    NotBuilt,
    Failed { line: String },
}

// `()` is the error type pinned by tasks.md T011. Callers only need parse / no parse.
#[allow(clippy::result_unit_err)]
pub fn parse_status(stdout: &str) -> Result<StatusSnapshot, ()> {
    serde_json::from_str(stdout).map_err(|_| ())
}

pub fn classify(exit_ok: bool, stderr: &str) -> Option<Failure> {
    if stderr.contains("another sync is running") {
        return Some(Failure::Busy);
    }
    if stderr.contains("The index has not been built yet") {
        return Some(Failure::NotBuilt);
    }
    if exit_ok {
        return None;
    }
    let line = stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let stripped = line.strip_prefix("error: ").unwrap_or(line);
    Some(Failure::Failed {
        line: stripped.chars().take(80).collect(),
    })
}

pub fn format_age(secs: i64) -> String {
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3_600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3_600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

pub fn format_count(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut reversed = String::new();
    for (index, ch) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            reversed.push(',');
        }
        reversed.push(ch);
    }
    let grouped: String = reversed.chars().rev().collect();
    if n < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

pub fn parse_doctor(stdout: &str) -> Vec<Check> {
    const READABLE_ADVICE: &str = concat!(
        "Grant Full Disk Access to the app that launched ",
        "wame-tray (System Settings \u{2192} Privacy & Security)",
    );
    let mut checks = Vec::new();
    for line in stdout.lines() {
        let Some((name, rest)) = line.split_once(": ") else {
            continue;
        };
        // Only the four checks `wame doctor` emits (research.md T8); other lines are ignored.
        if !matches!(name, "database" | "readable" | "layout" | "index") {
            continue;
        }
        let (status, detail) = match rest.split_once(' ') {
            Some((status, detail)) => (status, detail),
            None => (rest, ""),
        };
        let ok = match status {
            "ok" => true,
            "FAIL" => false,
            _ => continue,
        };
        let detail = if name == "readable" && !ok {
            READABLE_ADVICE.to_string()
        } else {
            detail.to_string()
        };
        checks.push(Check {
            name: name.to_string(),
            ok,
            detail,
        });
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::{
        Check, Failure, StatusSnapshot, classify, format_age, format_count, parse_doctor,
        parse_status,
    };

    const READABLE_ADVICE: &str = "Grant Full Disk Access to the app that launched \
wame-tray (System Settings → Privacy & Security)";

    #[test]
    fn status_json_reads_the_snapshot_and_ignores_unknown_fields() {
        let stdout = concat!(
            r#"{"newest_message_at":"2026-11-28T13:58:40Z","messages":1200,"#,
            r#""warnings":["row missing","bad time"],"extra":true,"chats":40,"#,
            r#""index_age_seconds":733,"oldest_message_at":"2019-03-02T09:11:05Z","#,
            r#""last_sync_at":"2026-11-28T14:02:11Z"}"#,
            "\n",
        );
        let snap = parse_status(stdout).expect("status json");
        assert_eq!(
            snap,
            StatusSnapshot {
                last_sync_at: Some("2026-11-28T14:02:11Z".to_string()),
                index_age_seconds: 733,
                chats: 40,
                messages: 1200,
                warnings: vec!["row missing".to_string(), "bad time".to_string()],
            }
        );
        assert_eq!(format_age(snap.index_age_seconds), "12 min ago");
        assert_eq!(format_count(snap.chats), "40");
        assert_eq!(format_count(snap.messages), "1,200");
    }

    #[test]
    fn status_json_accepts_null_last_sync_and_zero_counts() {
        let stdout =
            r#"{"last_sync_at":null,"index_age_seconds":0,"chats":0,"messages":0,"warnings":[]}"#;
        let snap = parse_status(stdout).expect("null last sync");
        assert_eq!(
            snap,
            StatusSnapshot {
                last_sync_at: None,
                index_age_seconds: 0,
                chats: 0,
                messages: 0,
                warnings: Vec::new(),
            }
        );
        assert_eq!(format_age(0), "just now");
        assert_eq!(format_count(0), "0");

        let omitted = r#"{"index_age_seconds":0,"chats":0,"messages":0,"warnings":[]}"#;
        assert_eq!(parse_status(omitted).expect("omitted last sync"), snap);
    }

    #[test]
    fn status_json_rejects_unparseable_input() {
        let samples = [
            "",
            "   \n",
            "not json",
            "{",
            "[]",
            "null",
            "\"text\"",
            "{]",
            r#"{"last_sync_at":null,"chats":1,"messages":2,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"messages":2,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"chats":1,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"chats":1,"messages":2}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"chats":"40","messages":2,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1.5,"chats":1,"messages":2,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"chats":1,"messages":2,"warnings":{}}"#,
            r#"{"last_sync_at":1,"index_age_seconds":1,"chats":1,"messages":2,"warnings":[]}"#,
            r#"{"last_sync_at":null,"index_age_seconds":1,"chats":1,"messages":2,"warnings":[]},"#,
            "{}{}",
        ];
        for sample in samples {
            assert!(parse_status(sample).is_err(), "{sample:?}");
        }
    }

    #[test]
    fn classify_maps_busy_not_built_and_other_failures() {
        assert_eq!(classify(true, ""), None);
        assert_eq!(classify(true, "warning: fine\n"), None);
        assert_eq!(classify(true, "error: boom\n"), None);

        assert_eq!(
            classify(true, "note: another sync is running\n"),
            Some(Failure::Busy)
        );
        assert_eq!(
            classify(false, "error: another sync is running\nmore\n"),
            Some(Failure::Busy)
        );
        assert_eq!(
            classify(false, "The index has not been built yet. Run: wame sync\n"),
            Some(Failure::NotBuilt)
        );
        assert_eq!(
            classify(true, "The index has not been built yet\n"),
            Some(Failure::NotBuilt)
        );
        assert_eq!(
            classify(
                false,
                "another sync is running\nThe index has not been built yet\n",
            ),
            Some(Failure::Busy)
        );

        assert_eq!(
            classify(false, "Another sync is running\n"),
            Some(Failure::Failed {
                line: "Another sync is running".to_string(),
            })
        );
        assert_eq!(
            classify(false, "the index has not been built yet\n"),
            Some(Failure::Failed {
                line: "the index has not been built yet".to_string(),
            })
        );
        assert_eq!(
            classify(false, "another sync is run\n"),
            Some(Failure::Failed {
                line: "another sync is run".to_string(),
            })
        );
        assert_eq!(
            classify(false, "The index has not been built\n"),
            Some(Failure::Failed {
                line: "The index has not been built".to_string(),
            })
        );
    }

    #[test]
    fn classify_failed_line_is_first_non_empty_stripped_and_capped() {
        assert_eq!(
            classify(false, ""),
            Some(Failure::Failed {
                line: String::new(),
            })
        );
        assert_eq!(
            classify(false, "\n\n"),
            Some(Failure::Failed {
                line: String::new(),
            })
        );
        assert_eq!(
            classify(false, "\n\nerror: disk full\nignored\n"),
            Some(Failure::Failed {
                line: "disk full".to_string(),
            })
        );
        assert_eq!(
            classify(false, "\r\nerror: boom\r\nrest\r\n"),
            Some(Failure::Failed {
                line: "boom".to_string(),
            })
        );
        assert_eq!(
            classify(false, "error: error: kept\n"),
            Some(Failure::Failed {
                line: "error: kept".to_string(),
            })
        );
        assert_eq!(
            classify(false, "error:no-space\n"),
            Some(Failure::Failed {
                line: "error:no-space".to_string(),
            })
        );
        assert_eq!(
            classify(false, "plain failure\nerror: not this line\n"),
            Some(Failure::Failed {
                line: "plain failure".to_string(),
            })
        );
        assert_eq!(
            classify(false, "   \nreal\n"),
            Some(Failure::Failed {
                line: "real".to_string(),
            })
        );

        let eighty = "é".repeat(80);
        let stderr = format!("error: {eighty}Z\nsecond\n");
        assert_eq!(
            classify(false, &stderr),
            Some(Failure::Failed { line: eighty })
        );
        let exact = "b".repeat(80);
        assert_eq!(
            classify(false, &exact),
            Some(Failure::Failed { line: exact })
        );
        let longer = "c".repeat(81);
        assert_eq!(
            classify(false, &longer),
            Some(Failure::Failed {
                line: "c".repeat(80),
            })
        );
    }

    #[test]
    fn format_age_bucket_boundaries() {
        let cases = [
            (-3_600, "just now"),
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (119, "1 min ago"),
            (120, "2 min ago"),
            (733, "12 min ago"),
            (3_599, "59 min ago"),
            (3_600, "1 h ago"),
            (7_200, "2 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 d ago"),
            (172_800, "2 d ago"),
        ];
        for (secs, want) in cases {
            assert_eq!(format_age(secs), want, "{secs}");
        }
    }

    #[test]
    fn format_count_uses_thousands_separators() {
        let cases = [
            (0, "0"),
            (40, "40"),
            (999, "999"),
            (1_000, "1,000"),
            (1_200, "1,200"),
            (12_345, "12,345"),
            (1_234_567, "1,234,567"),
            (-1_234, "-1,234"),
            (-1_234_567, "-1,234,567"),
        ];
        for (n, want) in cases {
            assert_eq!(format_count(n), want, "{n}");
        }
    }

    #[test]
    fn parse_doctor_reads_checks_and_replaces_readable_failures() {
        let stdout = "\
database: ok /Users/a/ChatStorage.sqlite
readable: ok
layout: ok
warning: skipped row
index: ok age 12s
";
        assert_eq!(
            parse_doctor(stdout),
            vec![
                Check {
                    name: "database".to_string(),
                    ok: true,
                    detail: "/Users/a/ChatStorage.sqlite".to_string(),
                },
                Check {
                    name: "readable".to_string(),
                    ok: true,
                    detail: String::new(),
                },
                Check {
                    name: "layout".to_string(),
                    ok: true,
                    detail: String::new(),
                },
                Check {
                    name: "index".to_string(),
                    ok: true,
                    detail: "age 12s".to_string(),
                },
            ]
        );

        let failed = "\
database: ok /tmp/db: extra
readable: FAIL Operation not permitted
layout: FAIL a  b
noise
index: FAIL age never synced
other: FAIL not a known check
Readable: FAIL wrong case
warning: FAIL not a check
index: FAIL 
";
        assert_eq!(
            parse_doctor(failed),
            vec![
                Check {
                    name: "database".to_string(),
                    ok: true,
                    detail: "/tmp/db: extra".to_string(),
                },
                Check {
                    name: "readable".to_string(),
                    ok: false,
                    detail: READABLE_ADVICE.to_string(),
                },
                Check {
                    name: "layout".to_string(),
                    ok: false,
                    detail: "a  b".to_string(),
                },
                Check {
                    name: "index".to_string(),
                    ok: false,
                    detail: "age never synced".to_string(),
                },
                Check {
                    name: "index".to_string(),
                    ok: false,
                    detail: String::new(),
                },
            ]
        );
    }

    #[test]
    fn parse_doctor_ignores_unknown_lines() {
        let stdout = "\
warning: skipped
not a check
database: okay
database: FAILING
database: fail lower
: ok
database:FAIL
readable:FAIL no space

";
        assert_eq!(parse_doctor(stdout), Vec::<Check>::new());
        assert_eq!(parse_doctor(""), Vec::<Check>::new());
        assert_eq!(parse_doctor("\n\n"), Vec::<Check>::new());
    }

    #[test]
    fn parse_doctor_accepts_crlf_and_fail_without_detail() {
        let stdout = "database: ok\r\nreadable: FAIL\r\nlayout: FAIL \r\n";
        assert_eq!(
            parse_doctor(stdout),
            vec![
                Check {
                    name: "database".to_string(),
                    ok: true,
                    detail: String::new(),
                },
                Check {
                    name: "readable".to_string(),
                    ok: false,
                    detail: READABLE_ADVICE.to_string(),
                },
                Check {
                    name: "layout".to_string(),
                    ok: false,
                    detail: String::new(),
                },
            ]
        );
    }
}
