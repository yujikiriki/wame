//! `config.toml`: every key from the configuration contract, with defaults.

use serde::Deserializer;
use serde::{Deserialize, Serialize};

const MAX_MESSAGES_PER_CALL: u32 = 200;
const MAX_CHARS_PER_CALL: u32 = 40_000;

/// Effective configuration. Missing keys take the contract defaults.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub index: Index,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub stats: Stats,
    #[serde(default)]
    pub audit: Audit,
}

impl Config {
    /// Reads a configuration document.
    ///
    /// Every key is optional. An unknown key produces an error that includes
    /// the key. `limits.max_messages_per_call` and `limits.max_chars_per_call`
    /// must be at least 1; values above 200 and 40_000 are clamped down to
    /// those caps.
    pub fn from_toml(document: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(document)
    }
}

/// `source.path` overrides WhatsApp database auto-detection when set.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

fn default_stale_after_minutes() -> u32 {
    10
}

fn default_reply_window_days() -> u32 {
    14
}

/// Index freshness and the incremental re-read window.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    #[serde(default = "default_stale_after_minutes")]
    pub stale_after_minutes: u32,
    #[serde(default = "default_reply_window_days")]
    pub reply_window_days: u32,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            stale_after_minutes: default_stale_after_minutes(),
            reply_window_days: default_reply_window_days(),
        }
    }
}

/// `scope.mode`: keep every chat, or only the allowlist.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
pub enum ScopeMode {
    #[default]
    #[serde(rename = "all")]
    All,
    #[serde(rename = "allowlist")]
    Allowlist,
}

/// Chats and contacts kept or dropped at sync time.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    #[serde(default)]
    pub mode: ScopeMode,
    #[serde(default)]
    pub exclude_chats: Vec<String>,
    #[serde(default)]
    pub exclude_contacts: Vec<String>,
    #[serde(default)]
    pub allow_chats: Vec<String>,
}

fn default_max_messages_per_call() -> u32 {
    MAX_MESSAGES_PER_CALL
}

fn default_max_chars_per_call() -> u32 {
    MAX_CHARS_PER_CALL
}

fn deserialize_capped<'de, D>(deserializer: D, key: &str, cap: u32) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(<D::Error as serde::de::Error>::custom(format!(
            "{key} must be at least 1"
        )));
    }
    let clamped = value.min(u64::from(cap));
    Ok(u32::try_from(clamped).unwrap_or(cap))
}

fn deserialize_max_messages<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_capped(deserializer, "max_messages_per_call", MAX_MESSAGES_PER_CALL)
}

fn deserialize_max_chars<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_capped(deserializer, "max_chars_per_call", MAX_CHARS_PER_CALL)
}

/// Per-call result bounds. Zero is an error. Values above the caps are clamped down.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(
        default = "default_max_messages_per_call",
        deserialize_with = "deserialize_max_messages"
    )]
    pub max_messages_per_call: u32,
    #[serde(
        default = "default_max_chars_per_call",
        deserialize_with = "deserialize_max_chars"
    )]
    pub max_chars_per_call: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_messages_per_call: default_max_messages_per_call(),
            max_chars_per_call: default_max_chars_per_call(),
        }
    }
}

fn default_starter_gap_hours() -> u32 {
    6
}

/// Gap that counts a message as starting a conversation.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    #[serde(default = "default_starter_gap_hours")]
    pub starter_gap_hours: u32,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            starter_gap_hours: default_starter_gap_hours(),
        }
    }
}

fn default_audit_enabled() -> bool {
    true
}

fn default_hash_queries() -> bool {
    false
}

/// Audit log switch and whether search queries are stored hashed.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    #[serde(default = "default_audit_enabled")]
    pub enabled: bool,
    #[serde(default = "default_hash_queries")]
    pub hash_queries: bool,
}

impl Default for Audit {
    fn default() -> Self {
        Self {
            enabled: default_audit_enabled(),
            hash_queries: default_hash_queries(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Audit, Config, Index, Limits, Scope, ScopeMode, Source, Stats};
    use proptest::prelude::*;

    fn contract_defaults() -> Config {
        Config {
            source: Source { path: None },
            index: Index {
                stale_after_minutes: 10,
                reply_window_days: 14,
            },
            scope: Scope {
                mode: ScopeMode::All,
                exclude_chats: Vec::new(),
                exclude_contacts: Vec::new(),
                allow_chats: Vec::new(),
            },
            limits: Limits {
                max_messages_per_call: 200,
                max_chars_per_call: 40_000,
            },
            stats: Stats {
                starter_gap_hours: 6,
            },
            audit: Audit {
                enabled: true,
                hash_queries: false,
            },
        }
    }

    #[test]
    fn defaults_when_every_key_is_missing() {
        assert_eq!(Config::from_toml("").unwrap(), contract_defaults());
        assert_eq!(
            Config::from_toml("\n# nothing here\n").unwrap(),
            contract_defaults()
        );
    }

    #[test]
    fn defaults_fill_keys_omitted_from_a_partial_document() {
        let document = "\
[index]
stale_after_minutes = 3

[limits]
max_chars_per_call = 80

[audit]
hash_queries = true
";
        let config = Config::from_toml(document).unwrap();
        assert_eq!(config.source.path, None);
        assert_eq!(config.index.stale_after_minutes, 3);
        assert_eq!(config.index.reply_window_days, 14);
        assert_eq!(config.scope.mode, ScopeMode::All);
        assert_eq!(config.scope.exclude_chats, Vec::<String>::new());
        assert_eq!(config.scope.exclude_contacts, Vec::<String>::new());
        assert_eq!(config.scope.allow_chats, Vec::<String>::new());
        assert_eq!(config.limits.max_messages_per_call, 200);
        assert_eq!(config.limits.max_chars_per_call, 80);
        assert_eq!(config.stats.starter_gap_hours, 6);
        assert!(config.audit.enabled);
        assert!(config.audit.hash_queries);
    }

    #[test]
    fn documented_sample_keeps_every_default() {
        let document = r#"
[source]
# path = "/absolute/path/to/ChatStorage.sqlite"

[index]
stale_after_minutes = 10
reply_window_days   = 14

[scope]
mode             = "all"
exclude_chats    = []
exclude_contacts = []
allow_chats      = []

[limits]
max_messages_per_call = 200
max_chars_per_call    = 40000

[stats]
starter_gap_hours = 6

[audit]
enabled      = true
hash_queries = false
"#;
        assert_eq!(Config::from_toml(document).unwrap(), contract_defaults());
    }

    #[test]
    fn full_file_reads_every_key() {
        let document = r#"
[source]
path = "/tmp/ChatStorage.sqlite"

[index]
reply_window_days = 3
stale_after_minutes = 25

[scope]
allow_chats = ["bob@s.whatsapp.net", "Ada"]
exclude_contacts = ["carol@s.whatsapp.net"]
exclude_chats = ["zoe", "Ada"]
mode = "allowlist"

[limits]
max_chars_per_call = 1000
max_messages_per_call = 50

[stats]
starter_gap_hours = 2

[audit]
hash_queries = true
enabled = false
"#;
        let expected = Config {
            source: Source {
                path: Some("/tmp/ChatStorage.sqlite".to_owned()),
            },
            index: Index {
                stale_after_minutes: 25,
                reply_window_days: 3,
            },
            scope: Scope {
                mode: ScopeMode::Allowlist,
                exclude_chats: vec!["zoe".to_owned(), "Ada".to_owned()],
                exclude_contacts: vec!["carol@s.whatsapp.net".to_owned()],
                allow_chats: vec!["bob@s.whatsapp.net".to_owned(), "Ada".to_owned()],
            },
            limits: Limits {
                max_messages_per_call: 50,
                max_chars_per_call: 1000,
            },
            stats: Stats {
                starter_gap_hours: 2,
            },
            audit: Audit {
                enabled: false,
                hash_queries: true,
            },
        };
        assert_eq!(Config::from_toml(document).unwrap(), expected);
    }

    #[test]
    fn unknown_key_is_rejected_and_named() {
        let documents = [
            "foo = 1\n",
            "[source]\nfoo = 1\n",
            "[index]\nfoo = 1\n",
            "[scope]\nfoo = 1\n",
            "[limits]\nfoo = 1\n",
            "[stats]\nfoo = 1\n",
            "[audit]\nfoo = 1\n",
        ];
        for document in documents {
            let err = Config::from_toml(document).unwrap_err();
            assert!(err.to_string().contains("foo"), "{document}\n{err}");
        }
    }

    #[test]
    fn parsed_config_roundtrips_through_toml() {
        let without_path = Config::from_toml("").unwrap();
        let without_path_text = toml::to_string(&without_path).unwrap();
        assert_eq!(Config::from_toml(&without_path_text).unwrap(), without_path);

        let with_path =
            Config::from_toml("[source]\npath = \"/tmp/ChatStorage.sqlite\"\n").unwrap();
        let with_path_text = toml::to_string(&with_path).unwrap();
        assert_eq!(Config::from_toml(&with_path_text).unwrap(), with_path);
    }

    #[test]
    fn scope_mode_must_be_all_or_allowlist() {
        let err = Config::from_toml("[scope]\nmode = \"none\"\n").unwrap_err();
        assert!(err.to_string().contains("none"), "{err}");
    }

    #[test]
    fn clamping_lowers_limits_above_the_caps_only() {
        let above = Config::from_toml(
            "[limits]\nmax_messages_per_call = 201\nmax_chars_per_call = 40001\n",
        )
        .unwrap();
        assert_eq!(above.limits.max_messages_per_call, 200);
        assert_eq!(above.limits.max_chars_per_call, 40_000);

        let at_cap = Config::from_toml(
            "[limits]\nmax_messages_per_call = 200\nmax_chars_per_call = 40000\n",
        )
        .unwrap();
        assert_eq!(at_cap.limits.max_messages_per_call, 200);
        assert_eq!(at_cap.limits.max_chars_per_call, 40_000);

        let lowered =
            Config::from_toml("[limits]\nmax_messages_per_call = 1\nmax_chars_per_call = 1\n")
                .unwrap();
        assert_eq!(lowered.limits.max_messages_per_call, 1);
        assert_eq!(lowered.limits.max_chars_per_call, 1);

        let huge = Config::from_toml(
            "[limits]\nmax_messages_per_call = 5000000000\nmax_chars_per_call = 999999999999\n",
        )
        .unwrap();
        assert_eq!(huge.limits.max_messages_per_call, 200);
        assert_eq!(huge.limits.max_chars_per_call, 40_000);

        let widest_document = format!(
            "[limits]\nmax_messages_per_call = {}\nmax_chars_per_call = {}\n",
            u64::MAX,
            u64::MAX
        );
        let widest = Config::from_toml(&widest_document).unwrap();
        assert_eq!(widest.limits.max_messages_per_call, 200);
        assert_eq!(widest.limits.max_chars_per_call, 40_000);
    }

    #[test]
    fn zero_limit_is_rejected_and_names_the_key() {
        let messages = Config::from_toml("[limits]\nmax_messages_per_call = 0\n").unwrap_err();
        let messages = messages.to_string();
        assert!(messages.contains("max_messages_per_call"), "{messages}");
        assert!(messages.contains("at least 1"), "{messages}");

        let chars = Config::from_toml("[limits]\nmax_chars_per_call = 0\n").unwrap_err();
        let chars = chars.to_string();
        assert!(chars.contains("max_chars_per_call"), "{chars}");
        assert!(chars.contains("at least 1"), "{chars}");
    }

    proptest! {
        #[test]
        fn any_message_limit_is_at_most_200(value in 1u64..=u64::try_from(i64::MAX).unwrap()) {
            let document = format!("[limits]\nmax_messages_per_call = {value}\n");
            let config = Config::from_toml(&document).unwrap();
            let got = config.limits.max_messages_per_call;
            if value <= 200 {
                prop_assert_eq!(u64::from(got), value);
            } else {
                prop_assert_eq!(got, 200);
            }
            prop_assert!(got <= 200);
            prop_assert_eq!(config.limits.max_chars_per_call, 40_000);
        }

        #[test]
        fn any_char_limit_is_at_most_40000(value in 1u64..=u64::try_from(i64::MAX).unwrap()) {
            let document = format!("[limits]\nmax_chars_per_call = {value}\n");
            let config = Config::from_toml(&document).unwrap();
            let got = config.limits.max_chars_per_call;
            if value <= 40_000 {
                prop_assert_eq!(u64::from(got), value);
            } else {
                prop_assert_eq!(got, 40_000);
            }
            prop_assert!(got <= 40_000);
            prop_assert_eq!(config.limits.max_messages_per_call, 200);
        }
    }
}
