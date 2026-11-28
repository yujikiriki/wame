# Contract: `wame status [--json]`

This extends `specs/001-whatsapp-mcp-server/contracts/cli.md`; the implementation adds a `status`
section there (FR-041).

```
wame status [--json]
```

It reads the index read-only. It never takes the sync lock, never syncs and writes nothing.

## Human output (stdout, exit 0)

```
last sync: 2026-11-28T14:02:11Z (12 min ago)
newest message: 2026-11-28T13:58:40Z
oldest message: 2019-03-02T09:11:05Z
chats: 40
messages: 1200
warning: <stored warning text>          # one line per stored warning, omitted when none
```

- Times are printed exactly as stored (`SyncStatus` `Timestamp` strings).
- The age uses the same buckets as the tray: just now, N min, N h, N d ago. It comes from
  `index_age_seconds`.
- A missing newest or oldest time prints `-`.

## `--json` (stdout, exit 0)

One line holding exactly one JSON object: the serde serialisation of `mcp::types::SyncStatus`, the
same object `get_sync_status` returns in `structuredContent`, with no runtime warnings merged in.

```json
{"last_sync_at":"2026-11-28T14:02:11Z","newest_message_at":"…","oldest_message_at":"…","chats":40,"messages":1200,"index_age_seconds":733,"warnings":[]}
```

An insta snapshot test pins the key set and the key order. The test redacts the volatile values.

## Errors (stderr, exit 1, both forms)

| Condition | stderr (the whole line, exactly; `main` prints the error with no prefix) |
|---|---|
| `index.db` is missing or zero-length, or `meta.last_sync_unix` is absent | `The index has not been built yet. Run: wame sync` |
| older schema version | the existing `OLD_INDEX` text |
| unreadable | the existing `READ_FAILED` text |
| bad stored time, last sync or warnings | the existing `BAD_TIME` / `BAD_SYNC_TIME` / `BAD_WARNINGS` texts |

These are the same constants the MCP tool uses (`src/mcp/server.rs`). Tests assert them verbatim.
