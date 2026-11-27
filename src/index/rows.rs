//! Owned rows handed from `source` to `index`.
//!
//! Field names follow data-model.md, section "Rows handed from source to index".
//! Strings are owned so a batch outlives the snapshot it was decoded from.

/// Chat row as decoded, before the index resolves a display name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceChat {
    /// Source `ZWACHATSESSION.Z_PK`.
    pub pk: i64,
    /// `ZCONTACTJID`.
    pub jid: String,
    /// `direct`, `group`, or `broadcast`.
    pub kind: String,
    /// `ZPARTNERNAME` when the source value is present.
    ///
    /// `None` means missing. An empty string is a present but empty name.
    pub partner_name: Option<String>,
    /// Whether the chat is archived.
    pub archived: bool,
}

/// Person row with the two source names still separate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePerson {
    pub jid: String,
    /// Address-book full name when that source row exists.
    pub address_book_name: Option<String>,
    /// Profile push name when that source row exists.
    pub push_name: Option<String>,
}

/// Message row as decoded. `ts` is Unix seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceMessage {
    /// Source `ZWAMESSAGE.Z_PK`.
    pub pk: i64,
    /// `ZCHATSESSION` of this message.
    pub chat_pk: i64,
    /// Unix seconds.
    pub ts: i64,
    /// `ZISFROMME`.
    pub outgoing: bool,
    /// Sender address when the source has one.
    pub sender_jid: Option<String>,
    /// Type name from the source mapping (`text`, `image`, `other`, …).
    pub kind: String,
    /// Body or caption.
    pub text: Option<String>,
    /// Media file name.
    pub media_name: Option<String>,
    /// Media size in bytes when the source has one.
    ///
    /// `Some(0)` is a known empty file. `None` means the size was not in the source.
    pub media_size: Option<i64>,
    /// `ZPARENTMESSAGE` when present.
    pub reply_to_pk: Option<i64>,
    /// `ZSTANZAID` when present.
    pub stanza_id: Option<String>,
    /// Deleted for everyone on the source row, before the index keeps stored text.
    pub source_deleted: bool,
}

/// Everything one decode pass hands to sync.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncBatch {
    pub chats: Vec<SourceChat>,
    pub people: Vec<SourcePerson>,
    pub messages: Vec<SourceMessage>,
    /// `OwnJabberID` when the preferences plist contained it.
    pub own_jid: Option<String>,
    /// Primary keys of source messages seen in the reply window, in read order.
    ///
    /// Not required to match [`Self::messages`]: a key can appear here without a
    /// message row, and the same key can appear more than once.
    pub source_pks_in_window: Vec<i64>,
    /// Warnings from this decode. These strings are not a place for message text.
    pub warnings: Vec<String>,
}

/// Config `scope.mode`: `"all"` or `"allowlist"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeMode {
    /// `"all"`.
    All,
    /// `"allowlist"`.
    Allowlist,
}

/// Configured exclusion and allowlist lists, in the order given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub mode: ScopeMode,
    /// Chat display names or JIDs, in the order given.
    pub exclude_chats: Vec<String>,
    /// Contact JIDs, in the order given.
    pub exclude_contacts: Vec<String>,
    /// Chat display names or JIDs, in the order given.
    pub allow_chats: Vec<String>,
}
