# Data Model: wa-mcp

Phase 1 output for [plan.md](plan.md). Source names are the assumed WhatsApp layout (spec FR-003);
the single mapping file `src/source/mapping.rs` holds them.

## Source (read-only, from the snapshot)

| Source | Fields read | Required |
|---|---|---|
| `ZWAMESSAGE` | `Z_PK`, `ZCHATSESSION`, `ZTEXT`, `ZISFROMME`, `ZMESSAGEDATE` | yes |
| `ZWAMESSAGE` | `ZFROMJID`, `ZGROUPMEMBER`, `ZMESSAGETYPE`, `ZSTANZAID`, `ZPUSHNAME`, `ZMEDIAITEM`, `ZPARENTMESSAGE` | no |
| `ZWACHATSESSION` | `Z_PK`, `ZCONTACTJID`, `ZSESSIONTYPE` (0 direct, 1 group, 2 broadcast), `ZPARTNERNAME` | yes |
| `ZWACHATSESSION` | `ZARCHIVED`, `ZLASTMESSAGEDATE` | no |
| `ZWAGROUPMEMBER` | `Z_PK`, `ZMEMBERJID`, `ZCONTACTNAME` | no |
| `ZWAMEDIAITEM` | `Z_PK`, `ZTITLE`, `ZMEDIALOCALPATH` (file name only), `ZFILESIZE` | no |
| `ZWAPROFILEPUSHNAME` | `ZJID`, `ZPUSHNAME` | no |
| `ContactsV2.sqlite` | `ZWAADDRESSBOOKCONTACT.{ZWHATSAPPID, ZFULLNAME}` (assumed; confirmed by T003) | no |
| preferences plist | `OwnJabberID` | no (without it, "me" comes from `ZISFROMME` only) |

Conversions: `ts = ZMESSAGEDATE + 978307200` (Cocoa → Unix seconds, truncated). Phone = the digits
before `@` of an `@s.whatsapp.net` JID.

Type codes (`ZMESSAGETYPE` → `kind`): 0 text, 1 image, 2 video, 3 voice, 4 contact, 5 location,
6 system, 7 text (link), 8 document, 14 deleted, 15 sticker; anything else `other` (+1 warning
count per code). `audio` and `call` are assigned only when the owner's recon confirms their codes.

## Rows handed from `source` to `index` (plain structs in `index`)

- `SourceChat { pk, jid, kind, partner_name, archived }`
- `SourcePerson { jid, address_book_name, push_name }`
- `SourceMessage { pk, chat_pk, ts, outgoing, sender_jid, kind, text, media_name, media_size,
  reply_to_pk, stanza_id, source_deleted }`
- `SyncBatch { chats, people, messages, own_jid, source_pks_in_window, warnings }`

## Index (`index.db`, mode 0600, WAL)

```sql
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
-- schema_version, last_sync_unix, high_water_pk, source_path, warnings (JSON array)

CREATE TABLE chat (
  id          INTEGER PRIMARY KEY,           -- source Z_PK
  jid         TEXT NOT NULL,
  name        TEXT NOT NULL,                 -- resolved display name
  kind        TEXT NOT NULL CHECK (kind IN ('direct','group','broadcast')),
  archived    INTEGER NOT NULL DEFAULT 0,
  last_msg_ts INTEGER,
  msg_count   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE person (
  jid   TEXT PRIMARY KEY,
  name  TEXT,                                -- resolved per FR-006
  phone TEXT,
  is_me INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE message (
  id         INTEGER PRIMARY KEY,            -- source Z_PK
  chat_id    INTEGER NOT NULL REFERENCES chat(id) ON DELETE CASCADE,
  ts         INTEGER NOT NULL,               -- Unix seconds
  sender_jid TEXT,                           -- NULL for outgoing
  outgoing   INTEGER NOT NULL,
  kind       TEXT NOT NULL,
  text       TEXT,                           -- body or caption
  media_name TEXT,
  media_size INTEGER,
  reply_to   INTEGER,
  stanza_id  TEXT,
  deleted    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX message_chat_ts ON message(chat_id, ts, id);
CREATE INDEX message_ts      ON message(ts, id);
CREATE INDEX message_sender  ON message(sender_jid, ts);

CREATE VIRTUAL TABLE message_fts USING fts5(
  text, content='message', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);
-- AFTER INSERT / UPDATE OF text / DELETE triggers keep message_fts in step with message.
```

Pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`. A `schema_version` other than
the binary's makes `sync` do a full rebuild and `serve` report "run `wa-mcp sync --full`". No
migration framework.

Not stored, by decision: excluded chats and their messages (research R8); a `source_hash` (no
consumer).

## Validation and rules

- Chat display name: group/broadcast → `ZPARTNERNAME`; direct → the person's resolved name.
- Person name (FR-006): address-book name → chat partner name → push name → phone number.
- Group sender (FR-005): `ZGROUPMEMBER → ZWAGROUPMEMBER.ZMEMBERJID`, else `ZFROMJID`.
- Scope (FR-036): `mode = all` keeps every chat except `exclude_chats` (names or JIDs) and the
  direct chats of `exclude_contacts` (JIDs); `mode = allowlist` keeps only `allow_chats`; exclusion
  wins over allowlist. A contact's group messages are never removed by scope.
- `list_contacts` population (FR-020): people with at least one message or direct chat in the index.

## Message state transitions (per source `Z_PK`)

```
absent ──insert──▶ live ──edit (text changes)──▶ live
                    │
                    ├─delete for everyone──▶ deleted (text and kind kept if stored; deleted=1)
                    │
                    └─row gone from source within window──▶ absent (removed from index)
first seen already deleted ──▶ deleted (kind 'deleted', text NULL)
chat leaves scope ──▶ chat and its messages removed
```

## Output entities (MCP and CLI JSON)

See [contracts/mcp-tools.md](contracts/mcp-tools.md) for `ChatOut`, `MessageOut`, `Hit`,
`ContactOut`, `Stats`, `SyncStatus`, `Page<T>`.
