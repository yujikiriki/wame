//! Source table and column names, the required and optional sets, and the
//! `ZMESSAGETYPE` → `message.kind` table (FR-003, FR-007).

pub mod message {
    pub const TABLE: &str = "ZWAMESSAGE";
    pub const Z_PK: &str = "Z_PK";
    pub const ZCHATSESSION: &str = "ZCHATSESSION";
    pub const ZTEXT: &str = "ZTEXT";
    pub const ZISFROMME: &str = "ZISFROMME";
    pub const ZMESSAGEDATE: &str = "ZMESSAGEDATE";
    pub const ZFROMJID: &str = "ZFROMJID";
    pub const ZGROUPMEMBER: &str = "ZGROUPMEMBER";
    pub const ZMESSAGETYPE: &str = "ZMESSAGETYPE";
    pub const ZSTANZAID: &str = "ZSTANZAID";
    pub const ZPUSHNAME: &str = "ZPUSHNAME";
    pub const ZMEDIAITEM: &str = "ZMEDIAITEM";
    pub const ZPARENTMESSAGE: &str = "ZPARENTMESSAGE";
}

pub mod chat_session {
    pub const TABLE: &str = "ZWACHATSESSION";
    pub const Z_PK: &str = "Z_PK";
    pub const ZCONTACTJID: &str = "ZCONTACTJID";
    pub const ZSESSIONTYPE: &str = "ZSESSIONTYPE";
    pub const ZPARTNERNAME: &str = "ZPARTNERNAME";
    pub const ZARCHIVED: &str = "ZARCHIVED";
    pub const ZLASTMESSAGEDATE: &str = "ZLASTMESSAGEDATE";
}

pub mod group_member {
    pub const TABLE: &str = "ZWAGROUPMEMBER";
    pub const Z_PK: &str = "Z_PK";
    pub const ZMEMBERJID: &str = "ZMEMBERJID";
    pub const ZCONTACTNAME: &str = "ZCONTACTNAME";
}

pub mod media_item {
    pub const TABLE: &str = "ZWAMEDIAITEM";
    pub const Z_PK: &str = "Z_PK";
    pub const ZTITLE: &str = "ZTITLE";
    pub const ZMEDIALOCALPATH: &str = "ZMEDIALOCALPATH";
    pub const ZFILESIZE: &str = "ZFILESIZE";
}

pub mod profile_push_name {
    pub const TABLE: &str = "ZWAPROFILEPUSHNAME";
    pub const ZJID: &str = "ZJID";
    pub const ZPUSHNAME: &str = "ZPUSHNAME";
}

pub mod contacts {
    pub const DATABASE: &str = "ContactsV2.sqlite";
    pub const TABLE: &str = "ZWAADDRESSBOOKCONTACT";
    pub const ZWHATSAPPID: &str = "ZWHATSAPPID";
    pub const ZFULLNAME: &str = "ZFULLNAME";
}

pub mod preferences {
    pub const OWN_JABBER_ID: &str = "OwnJabberID";
}

/// One source column. Ordering is byte-wise on `table`, then on `name`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Column {
    pub table: &'static str,
    pub name: &'static str,
}

const fn column(table: &'static str, name: &'static str) -> Column {
    Column { table, name }
}

/// Columns of `ChatStorage.sqlite` whose absence stops the sync.
pub const REQUIRED: &[Column] = &[
    column(message::TABLE, message::Z_PK),
    column(message::TABLE, message::ZCHATSESSION),
    column(message::TABLE, message::ZTEXT),
    column(message::TABLE, message::ZISFROMME),
    column(message::TABLE, message::ZMESSAGEDATE),
    column(chat_session::TABLE, chat_session::Z_PK),
    column(chat_session::TABLE, chat_session::ZCONTACTJID),
    column(chat_session::TABLE, chat_session::ZSESSIONTYPE),
    column(chat_session::TABLE, chat_session::ZPARTNERNAME),
];

/// Columns of `ChatStorage.sqlite` whose absence is a warning.
pub const OPTIONAL: &[Column] = &[
    column(message::TABLE, message::ZFROMJID),
    column(message::TABLE, message::ZGROUPMEMBER),
    column(message::TABLE, message::ZMESSAGETYPE),
    column(message::TABLE, message::ZSTANZAID),
    column(message::TABLE, message::ZPUSHNAME),
    column(message::TABLE, message::ZMEDIAITEM),
    column(message::TABLE, message::ZPARENTMESSAGE),
    column(chat_session::TABLE, chat_session::ZARCHIVED),
    column(chat_session::TABLE, chat_session::ZLASTMESSAGEDATE),
    column(group_member::TABLE, group_member::Z_PK),
    column(group_member::TABLE, group_member::ZMEMBERJID),
    column(group_member::TABLE, group_member::ZCONTACTNAME),
    column(media_item::TABLE, media_item::Z_PK),
    column(media_item::TABLE, media_item::ZTITLE),
    column(media_item::TABLE, media_item::ZMEDIALOCALPATH),
    column(media_item::TABLE, media_item::ZFILESIZE),
    column(profile_push_name::TABLE, profile_push_name::ZJID),
    column(profile_push_name::TABLE, profile_push_name::ZPUSHNAME),
];

/// Columns of [`contacts::DATABASE`]. The file and every column are optional.
pub const CONTACTS_COLUMNS: &[Column] = &[
    column(contacts::TABLE, contacts::ZWHATSAPPID),
    column(contacts::TABLE, contacts::ZFULLNAME),
];

pub const KIND_TEXT: &str = "text";
pub const KIND_IMAGE: &str = "image";
pub const KIND_VIDEO: &str = "video";
pub const KIND_AUDIO: &str = "audio";
pub const KIND_VOICE: &str = "voice";
pub const KIND_DOCUMENT: &str = "document";
pub const KIND_STICKER: &str = "sticker";
pub const KIND_LOCATION: &str = "location";
pub const KIND_CONTACT: &str = "contact";
pub const KIND_CALL: &str = "call";
pub const KIND_SYSTEM: &str = "system";
pub const KIND_DELETED: &str = "deleted";
pub const KIND_OTHER: &str = "other";

/// Confirmed `ZMESSAGETYPE` codes. Code 7 is a link message and maps to `text`.
/// `audio` and `call` have no code until schema recon assigns one.
pub const MESSAGE_TYPE_CODES: &[(i64, &str)] = &[
    (0, KIND_TEXT),
    (1, KIND_IMAGE),
    (2, KIND_VIDEO),
    (3, KIND_VOICE),
    (4, KIND_CONTACT),
    (5, KIND_LOCATION),
    (6, KIND_SYSTEM),
    (7, KIND_TEXT),
    (8, KIND_DOCUMENT),
    (14, KIND_DELETED),
    (15, KIND_STICKER),
];

pub fn message_kind(code: i64) -> &'static str {
    MESSAGE_TYPE_CODES
        .iter()
        .find(|entry| entry.0 == code)
        .map_or(KIND_OTHER, |entry| entry.1)
}

pub const CHAT_DIRECT: &str = "direct";
pub const CHAT_GROUP: &str = "group";
pub const CHAT_BROADCAST: &str = "broadcast";

/// `ZSESSIONTYPE` codes: 0 direct, 1 group, 2 broadcast.
pub const SESSION_TYPE_CODES: &[(i64, &str)] =
    &[(0, CHAT_DIRECT), (1, CHAT_GROUP), (2, CHAT_BROADCAST)];

pub fn session_kind(code: i64) -> Option<&'static str> {
    SESSION_TYPE_CODES
        .iter()
        .find(|entry| entry.0 == code)
        .map(|entry| entry.1)
}

#[cfg(test)]
mod tests {
    use super::{
        CHAT_BROADCAST, CHAT_DIRECT, CHAT_GROUP, CONTACTS_COLUMNS, KIND_AUDIO, KIND_CALL,
        KIND_CONTACT, KIND_DELETED, KIND_DOCUMENT, KIND_IMAGE, KIND_LOCATION, KIND_OTHER,
        KIND_STICKER, KIND_SYSTEM, KIND_TEXT, KIND_VIDEO, KIND_VOICE, MESSAGE_TYPE_CODES, OPTIONAL,
        REQUIRED, SESSION_TYPE_CODES, chat_session, contacts, group_member, media_item, message,
        message_kind, preferences, profile_push_name, session_kind,
    };

    use proptest::prelude::*;

    fn qualified(table: &str, name: &str) -> String {
        format!("{table}.{name}")
    }

    fn qualified_columns(columns: &[super::Column]) -> Vec<String> {
        columns
            .iter()
            .map(|column| qualified(column.table, column.name))
            .collect()
    }

    #[test]
    fn required_columns_are_the_confirmed_set() {
        assert_eq!(
            qualified_columns(REQUIRED),
            vec![
                "ZWAMESSAGE.Z_PK",
                "ZWAMESSAGE.ZCHATSESSION",
                "ZWAMESSAGE.ZTEXT",
                "ZWAMESSAGE.ZISFROMME",
                "ZWAMESSAGE.ZMESSAGEDATE",
                "ZWACHATSESSION.Z_PK",
                "ZWACHATSESSION.ZCONTACTJID",
                "ZWACHATSESSION.ZSESSIONTYPE",
                "ZWACHATSESSION.ZPARTNERNAME",
            ]
        );
    }

    #[test]
    fn optional_chat_storage_columns_are_the_unconfirmed_set() {
        assert_eq!(
            qualified_columns(OPTIONAL),
            vec![
                "ZWAMESSAGE.ZFROMJID",
                "ZWAMESSAGE.ZGROUPMEMBER",
                "ZWAMESSAGE.ZMESSAGETYPE",
                "ZWAMESSAGE.ZSTANZAID",
                "ZWAMESSAGE.ZPUSHNAME",
                "ZWAMESSAGE.ZMEDIAITEM",
                "ZWAMESSAGE.ZPARENTMESSAGE",
                "ZWACHATSESSION.ZARCHIVED",
                "ZWACHATSESSION.ZLASTMESSAGEDATE",
                "ZWAGROUPMEMBER.Z_PK",
                "ZWAGROUPMEMBER.ZMEMBERJID",
                "ZWAGROUPMEMBER.ZCONTACTNAME",
                "ZWAMEDIAITEM.Z_PK",
                "ZWAMEDIAITEM.ZTITLE",
                "ZWAMEDIAITEM.ZMEDIALOCALPATH",
                "ZWAMEDIAITEM.ZFILESIZE",
                "ZWAPROFILEPUSHNAME.ZJID",
                "ZWAPROFILEPUSHNAME.ZPUSHNAME",
            ]
        );
    }

    #[test]
    fn contacts_database_and_own_jid_are_optional() {
        assert_eq!(contacts::DATABASE, "ContactsV2.sqlite");
        assert_eq!(
            qualified_columns(CONTACTS_COLUMNS),
            vec![
                "ZWAADDRESSBOOKCONTACT.ZWHATSAPPID",
                "ZWAADDRESSBOOKCONTACT.ZFULLNAME",
            ]
        );
        assert_eq!(preferences::OWN_JABBER_ID, "OwnJabberID");
    }

    #[test]
    fn required_and_optional_do_not_overlap() {
        for column in REQUIRED {
            assert!(
                !OPTIONAL.contains(column),
                "{}.{} is both required and optional",
                column.table,
                column.name
            );
            assert!(
                !CONTACTS_COLUMNS.contains(column),
                "{}.{} is both required and a contacts column",
                column.table,
                column.name
            );
        }
        for column in OPTIONAL {
            assert!(
                !CONTACTS_COLUMNS.contains(column),
                "{}.{} is listed in both ChatStorage and ContactsV2",
                column.table,
                column.name
            );
        }
    }

    #[test]
    fn source_names_match_the_data_model() {
        assert_eq!(message::TABLE, "ZWAMESSAGE");
        assert_eq!(message::Z_PK, "Z_PK");
        assert_eq!(message::ZCHATSESSION, "ZCHATSESSION");
        assert_eq!(message::ZTEXT, "ZTEXT");
        assert_eq!(message::ZISFROMME, "ZISFROMME");
        assert_eq!(message::ZMESSAGEDATE, "ZMESSAGEDATE");
        assert_eq!(message::ZFROMJID, "ZFROMJID");
        assert_eq!(message::ZGROUPMEMBER, "ZGROUPMEMBER");
        assert_eq!(message::ZMESSAGETYPE, "ZMESSAGETYPE");
        assert_eq!(message::ZSTANZAID, "ZSTANZAID");
        assert_eq!(message::ZPUSHNAME, "ZPUSHNAME");
        assert_eq!(message::ZMEDIAITEM, "ZMEDIAITEM");
        assert_eq!(message::ZPARENTMESSAGE, "ZPARENTMESSAGE");

        assert_eq!(chat_session::TABLE, "ZWACHATSESSION");
        assert_eq!(chat_session::Z_PK, "Z_PK");
        assert_eq!(chat_session::ZCONTACTJID, "ZCONTACTJID");
        assert_eq!(chat_session::ZSESSIONTYPE, "ZSESSIONTYPE");
        assert_eq!(chat_session::ZPARTNERNAME, "ZPARTNERNAME");
        assert_eq!(chat_session::ZARCHIVED, "ZARCHIVED");
        assert_eq!(chat_session::ZLASTMESSAGEDATE, "ZLASTMESSAGEDATE");

        assert_eq!(group_member::TABLE, "ZWAGROUPMEMBER");
        assert_eq!(group_member::Z_PK, "Z_PK");
        assert_eq!(group_member::ZMEMBERJID, "ZMEMBERJID");
        assert_eq!(group_member::ZCONTACTNAME, "ZCONTACTNAME");

        assert_eq!(media_item::TABLE, "ZWAMEDIAITEM");
        assert_eq!(media_item::Z_PK, "Z_PK");
        assert_eq!(media_item::ZTITLE, "ZTITLE");
        assert_eq!(media_item::ZMEDIALOCALPATH, "ZMEDIALOCALPATH");
        assert_eq!(media_item::ZFILESIZE, "ZFILESIZE");

        assert_eq!(profile_push_name::TABLE, "ZWAPROFILEPUSHNAME");
        assert_eq!(profile_push_name::ZJID, "ZJID");
        assert_eq!(profile_push_name::ZPUSHNAME, "ZPUSHNAME");

        assert_eq!(contacts::TABLE, "ZWAADDRESSBOOKCONTACT");
        assert_eq!(contacts::ZWHATSAPPID, "ZWHATSAPPID");
        assert_eq!(contacts::ZFULLNAME, "ZFULLNAME");
    }

    #[test]
    fn column_order_is_byte_wise_with_name_tiebreak() {
        let message_pk = super::Column {
            table: "ZWAMESSAGE",
            name: "Z_PK",
        };
        let message_text = super::Column {
            table: "ZWAMESSAGE",
            name: "ZTEXT",
        };
        // 'T' sorts before '_' by byte value.
        assert!(message_text < message_pk);
        let chat_pk = super::Column {
            table: "ZWACHATSESSION",
            name: "Z_PK",
        };
        // 'C' sorts before 'M'.
        assert!(chat_pk < message_pk);
        let message_pk_again = super::Column {
            table: "ZWAMESSAGE",
            name: "Z_PK",
        };
        assert_eq!(message_pk.cmp(&message_pk_again), std::cmp::Ordering::Equal);
        assert_ne!(message_pk, message_text);
    }

    #[test]
    fn kind_names_match_the_contract() {
        assert_eq!(KIND_TEXT, "text");
        assert_eq!(KIND_IMAGE, "image");
        assert_eq!(KIND_VIDEO, "video");
        assert_eq!(KIND_AUDIO, "audio");
        assert_eq!(KIND_VOICE, "voice");
        assert_eq!(KIND_DOCUMENT, "document");
        assert_eq!(KIND_STICKER, "sticker");
        assert_eq!(KIND_LOCATION, "location");
        assert_eq!(KIND_CONTACT, "contact");
        assert_eq!(KIND_CALL, "call");
        assert_eq!(KIND_SYSTEM, "system");
        assert_eq!(KIND_DELETED, "deleted");
        assert_eq!(KIND_OTHER, "other");
        assert_eq!(CHAT_DIRECT, "direct");
        assert_eq!(CHAT_GROUP, "group");
        assert_eq!(CHAT_BROADCAST, "broadcast");
    }

    #[test]
    fn every_listed_type_code_maps_to_its_kind() {
        let expected: [(i64, &str); 11] = [
            (0, "text"),
            (1, "image"),
            (2, "video"),
            (3, "voice"),
            (4, "contact"),
            (5, "location"),
            (6, "system"),
            (7, "text"),
            (8, "document"),
            (14, "deleted"),
            (15, "sticker"),
        ];
        assert_eq!(MESSAGE_TYPE_CODES, expected.as_slice());
        for (code, kind) in expected {
            assert_eq!(message_kind(code), kind, "code {code}");
        }
    }

    #[test]
    fn unknown_type_codes_map_to_other() {
        for code in [i64::MIN, -1, 9, 10, 11, 12, 13, 16, i64::MAX] {
            assert_eq!(message_kind(code), "other", "code {code}");
        }
    }

    // Separate match from [`MESSAGE_TYPE_CODES`], so a wrong table entry fails.
    fn kind_oracle(code: i64) -> &'static str {
        match code {
            0 | 7 => "text",
            1 => "image",
            2 => "video",
            3 => "voice",
            4 => "contact",
            5 => "location",
            6 => "system",
            8 => "document",
            14 => "deleted",
            15 => "sticker",
            _ => "other",
        }
    }

    proptest! {
        #[test]
        fn any_type_code_matches_the_kind_oracle(code in any::<i64>()) {
            prop_assert_eq!(message_kind(code), kind_oracle(code));
        }

        #[test]
        fn no_type_code_maps_to_audio_or_call(code in any::<i64>()) {
            let kind = message_kind(code);
            prop_assert_ne!(kind, "audio");
            prop_assert_ne!(kind, "call");
        }
    }

    #[test]
    fn session_type_codes_map_to_chat_kind() {
        let expected: [(i64, &str); 3] = [(0, "direct"), (1, "group"), (2, "broadcast")];
        assert_eq!(SESSION_TYPE_CODES, expected.as_slice());
        for (code, kind) in expected {
            assert_eq!(session_kind(code), Some(kind), "code {code}");
        }
    }

    #[test]
    fn unknown_session_type_is_not_a_chat_kind() {
        for code in [i64::MIN, -1, 3, i64::MAX] {
            assert_eq!(session_kind(code), None, "code {code}");
        }
    }
}
