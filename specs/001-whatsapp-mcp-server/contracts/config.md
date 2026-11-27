# Contract: configuration file

`~/Library/Application Support/wa-mcp/config.toml` (mode `0600`). Every key is optional; missing
keys take the defaults below. Unknown keys are an error naming the key.

```toml
[source]
# path = "/absolute/path/to/ChatStorage.sqlite"   # overrides auto-detection (FR-001)

[index]
stale_after_minutes = 10      # serve starts a child sync when the index is older (FR-029)
reply_window_days   = 14      # incremental sync re-reads this many days (FR-011)

[scope]
mode             = "all"      # "all" | "allowlist"
exclude_chats    = []         # chat names or JIDs; always wins
exclude_contacts = []         # JIDs; removes only the contact's direct chat (FR-036)
allow_chats      = []         # names or JIDs; used when mode = "allowlist"

[limits]
max_messages_per_call = 200   # may be lowered, not raised above 200
max_chars_per_call    = 40000 # may be lowered, not raised above 40000

[stats]
starter_gap_hours = 6         # FR-021

[audit]
enabled      = true
hash_queries = false          # FR-039
```

Scope names match chat display names exactly (case-insensitive); a name matching no chat is a
warning in the sync summary and in `get_sync_status`.

App directory layout:

```
~/Library/Application Support/wa-mcp/      0700
├─ config.toml                              0600
├─ index.db, index.db-wal, index.db-shm     0600
├─ index.lock                               0600
├─ audit.jsonl                              0600
└─ snapshot-<pid>-<ts>/                     0700, removed after each sync
```
