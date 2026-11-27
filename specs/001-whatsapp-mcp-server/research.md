# Research: wa-mcp

Phase 0 output for [plan.md](plan.md). Each entry: decision, rationale, alternatives. Library facts
were checked with context7 on 2026-11-27; pin exact versions at implementation time and re-check
the macro surface against the pinned `rmcp`.

## R1. MCP library and transport

- **Decision**: `rmcp` with `default-features = false` and features `server`, `macros`,
  `transport-io` (add `schemars` only if the pinned version gates the re-export behind it). Use
  `#[tool_router]` on the tool impl and `#[tool_handler(name = "wa-mcp", instructions = "...")]` on
  `impl ServerHandler`; no hand-written `get_info`. Use `rmcp::schemars` (re-export) so the schema
  crate version always matches `rmcp`.
- **Rationale**: `transport-io` is the server-side stdio transport. HTTP exists only behind
  `transport-streamable-http-*` features, which stay off (FR-034, constitution II). `tool_handler`
  accepts `instructions` directly, which removes the `get_info` override the input suggested.
- **Alternatives**: Hand-rolled JSON-RPC over stdio (rejected: reimplements a framework feature,
  constitution I); `tool_router(server_handler)` (rejected: cannot set instructions).

## R2. Async runtime

- **Decision**: `tokio` with `rt` and `macros`, `#[tokio::main(flavor = "current_thread")]` in
  `serve` only. Each tool call runs its SQLite work in `tokio::task::spawn_blocking`. Every other
  command is plain synchronous code.
- **Rationale**: `rmcp` needs tokio; nothing else does. A current-thread runtime plus the blocking
  pool is enough for one MCP client issuing calls mostly in sequence.
- **Alternatives**: multi-thread runtime (no measured need); async SQLite crates (extra layer).

## R3. SQLite access

- **Decision**: `rusqlite` with `bundled` only. Median and FTS query escaping are plain Rust. Window
  functions (`LAG`) are native SQL and need no rusqlite feature.
- **Rationale**: `bundled` compiles SQLite with FTS5 and removes the system-SQLite dependency.
  `functions`/`window`/`modern_sqlite` served custom aggregates the constitution forbids before
  measurement.
- **Alternatives**: `create_aggregate_function` median "for large scopes" (deferred until a
  benchmark shows the Rust median is too slow; constitution I).

## R4. Connections in `serve`

- **Decision**: open a fresh read-only connection (`SQLITE_OPEN_READ_ONLY`) per tool call inside
  `spawn_blocking`; no pool.
- **Rationale**: opening a local SQLite file costs well under a millisecond; a pool is an
  optimisation without a measurement. `serve` never writes (FR-029).
- **Alternatives**: a pool of 4 (input §2.5) — revisit only if the SC-001 benchmark shows
  connection setup matters.

## R5. Snapshot of the WhatsApp database

- **Decision**: as the input §2.2, with the private `0700` directory placed inside the app dir
  (`snapshot-<pid>-<ts>/`, so `purge` can remove leftovers after a crash); copy `-wal`, main file, `-shm` in that
  order with `std::fs::copy`; open the copy `SQLITE_OPEN_READ_ONLY`; `PRAGMA quick_check`; retry up
  to 3 times 2 s apart; remove the dir after sync (also on error, via a guard that deletes on drop).
  Missing `-wal`/`-shm` files are fine (copy what exists).
- **Rationale**: SQLite never touches the originals (FR-002, constitution II); the hash test
  (SC-004) proves it.
- **Alternatives**: SQLite backup API or `VACUUM INTO` (rejected: both open the original with
  SQLite). Skip-copy-when-unchanged optimisation (input risk 6): deferred until measured.

## R6. Source layout and schema guard

- **Decision**: one file `src/source/mapping.rs` holds every source table/column name, the
  required/optional split (spec FR-003 clarification) and the type-code table (FR-007). Required:
  `ZWAMESSAGE.{Z_PK, ZCHATSESSION, ZTEXT, ZISFROMME, ZMESSAGEDATE}`,
  `ZWACHATSESSION.{Z_PK, ZCONTACTJID, ZSESSIONTYPE, ZPARTNERNAME}`. Everything else is optional; the
  decoder builds its SELECT from the columns that exist and substitutes NULL for missing ones,
  recording one warning per missing optional item. `ContactsV2.sqlite` and the preferences plist
  are optional too.
- **Rationale**: the owner's recon later edits one file (spec assumption); no code path assumes an
  unverified column.
- **Alternatives**: a source trait so tests can feed rows (rejected: the synthetic fixture database
  already exercises the real decoder; `index` takes plain row structs anyway, see R7).

## R7. Module boundary between `source` and `index`

- **Decision**: `index` defines plain data structs for incoming rows (`SourceChat`, `SourcePerson`,
  `SourceMessage`) and a `sync::apply(conn, batch, scope, mode)` function. `source` decodes into
  those structs (so `source → index`, matching constitution V `index ← source`). `cli::sync`
  orchestrates: read `high_water_pk` from `index`, ask `source` for rows, hand them to `index`.
- **Rationale**: no trait, no generic; index tests build structs directly; source tests use the
  fixture database.
- **Alternatives**: index calling source (reverse edge, forbidden by constitution V).

## R8. Exclusion storage

- **Decision**: excluded chats are never stored: each sync resolves the scope (chat names or JIDs,
  contact JIDs → their direct chat, allowlist, exclusion wins) and, in the same transaction, deletes
  any stored chat now out of scope with its messages. No `excluded` column.
- **Rationale**: FR-036 requires removal anyway; a flag kept "so a later change can purge" solves
  nothing the per-sync scope check does not. One mechanism, one test (SC-005).
- **Alternatives**: `excluded` flag plus query-layer filter (input §2.7) — rejected as redundant
  state; the privacy tests cover every tool instead.

## R9. Incremental sync, deletions and full rebuild

- **Decision**:
  - Incremental: in one transaction, upsert source messages with `Z_PK > high_water_pk` or
    `ZMESSAGEDATE` within the last `reply_window_days`. A source row that now reads as deleted
    keeps the stored text and kind and sets `deleted = 1` (FR-009). A message stored in the window
    whose source row disappeared ("delete for me") is removed. Refresh `chat`, `person`,
    `msg_count`, `last_msg_ts` for touched chats; update `meta`.
  - Full: build `index.db.new` from scratch, then `ATTACH` the old index and copy text and kind
    for messages that are deleted with no text in the new index but have text in the old one; then
    rename over `index.db`.
  - Lock: `index.lock` with `std::fs::File::try_lock` (stable since Rust 1.89); a second sync exits
    1 with "another sync is running".
- **Rationale**: FR-011/012/013/015 with the clarified FR-009; the property test compares
  incremental against full over the same previous index.
- **Alternatives**: `fs2`/`fd-lock` crates (std covers it).

## R10. Time

- **Decision**: store Unix seconds. Format output with `time` (`local-offset`, `formatting`):
  `UtcOffset::local_offset_at(ts)` per timestamp (DST-correct), falling back to UTC with a warning
  when it returns `IndeterminateOffset`. Hour/weekday/month buckets in SQL with
  `strftime(..., 'unixepoch', 'localtime')`. One pure helper `index::time::to_iso` is shared by
  `mcp` and `cli`.
- **Rationale**: FR-021, FR-025; both paths use the system time zone.
- **Alternatives**: `chrono`/`jiff` (no gain here).

## R11. Search query language

- **Decision**: a pure tokenizer turns the user query into an FTS5 expression: bare words and
  `"phrases"` become quoted strings (internal `"` doubled), `OR` stays an operator, a trailing `*`
  on a word becomes a prefix query, everything else is literal inside quotes. FTS5 table uses
  `tokenize='unicode61 remove_diacritics 2'`; snippets via `snippet(message_fts, 0, '[', ']', '…',
  12)`.
- **Rationale**: FR-018; property test: no generated input produces an FTS5 syntax error.

## R12. Pagination cursors

- **Decision**: cursor = an opaque string `v1.<order>.<key>.<id>` where key is `ts` (chat reads,
  date-ranked search) or the bm25 rank (relevance search); parse errors return a tool error. Keyset
  predicates on `(key, id)`; no `OFFSET`.
- **Rationale**: FR-024 needs opacity to the caller, not encryption or base64; one plain format is
  enough and easy to debug.
- **Alternatives**: base64 JSON (input §2.4) — an extra encoding with no present need.

## R13. Result bounding

- **Decision**: one function `mcp::page::bound(items, limits) -> Page<T>` serialises items one by
  one and stops before exceeding `max_chars_per_call` or `max_messages_per_call`, setting
  `truncated` and `next_cursor` from the last kept item. Every tool returns through it.
- **Rationale**: FR-038, constitution III (one shared mechanism).

## R14. Audit log

- **Decision**: `cli` owns the audit file (path, creation with `0600`, `purge`) and passes an
  append handle into the `mcp` server at startup; `mcp` writes one JSON line per tool call (`ts`,
  `tool`, `args`, `count`). When `audit.hash_queries = true` (default false), the `query` argument
  is replaced by its SHA-256 hex (`sha2`).
- **Rationale**: FR-039. The file is a `cli` concern; writing the record happens at the `mcp` entry
  point, where constitution V allows effects.
- **Alternatives**: a callback trait from `cli` (indirection with one implementation).

## R15. Logging

- **Decision**: `tracing` + `tracing-subscriber` writing to stderr only.
- **Rationale**: stdout is reserved for MCP frames (FR-029); Claude Desktop already captures a
  server's stderr into its own log files. A rolling log file (input §2.5) has no present need.

## R16. `serve` startup sync

- **Decision**: if the index is older than `stale_after_minutes` and the source database is
  readable, spawn `std::env::current_exe()` with `sync`, `stdin`/`stdout` set to null and stderr
  inherited; keep the `Child`; `get_sync_status` calls `try_wait` and reports a non-zero exit code
  as a warning.
- **Rationale**: FR-029 clarification. Nulling the child's stdout is required, otherwise its output
  would corrupt the MCP stream.

## R17. Paths and configuration

- **Decision**: app dir `$HOME/Library/Application Support/wa-mcp/` built from `$HOME` (macOS
  only); created `0700`, files `0600`. Config is `config.toml` read with `serde` + `toml`, every
  field defaulted (input §2.6 plus `audit.hash_queries = false`, `stats.starter_gap_hours = 6`).
- **Rationale**: `directories::ProjectDirs` on macOS yields a bundle-style folder name that does not
  match the specified path; one line of std code does.

## R18. Install and launch agent

- **Decision**: `install` merges `mcpServers.whatsapp` into Claude Desktop's config with
  `serde_json` after copying the original to `claude_desktop_config.json.bak-<unix-ts>`; a
  malformed file stops with an error and is left untouched. For Claude Code it runs
  `claude mcp add whatsapp -- <abs path> serve` when `--claude-code` is given and `claude` is on
  PATH, otherwise prints it. `--launch-agent` writes `~/Library/LaunchAgents/dev.wa-mcp.sync.plist`
  (`plist` crate; `ProgramArguments = [<abs path>, "sync"]`, `StartInterval = 900`) and loads it
  with `launchctl bootstrap gui/<uid>`.
- **Rationale**: FR-030 and the background-job clarification.

## R19. No-network enforcement

- **Decision**: `deny.toml` bans `reqwest`, `hyper`, `h2`, `ureq`, `isahc`, `curl`, `openssl`,
  `native-tls`, `rustls`, `axum`, `tower-http`, `tungstenite`; CI/gate runs `cargo deny check bans`.
  A macOS test runs the binary's `sync` and `serve` under `sandbox-exec` with `(deny network*)` and
  fails on any network error or denied-operation log line.
- **Rationale**: FR-034, SC-006, constitution II.

## R20. Synthetic fixture

- **Decision**: `tests/support/fixture.rs` builds a `ChatStorage.sqlite` (WAL mode, assumed real
  table and column names, Cocoa timestamps, direct/group/broadcast chats, edits, deletions, all
  known type codes, Spanish and emoji text) at a chosen size, plus a preferences plist with
  `OwnJabberID`. Integration tests `mod support;` it; benches include it with `#[path]`. Options can
  drop optional columns to test the schema guard.
- **Rationale**: constitution IV (synthetic data only); no separate generator crate (constitution
  V).

## R21. Testing stack

- **Decision**: `cargo test` with `proptest` (escaping, cursors, time conversion, incremental ==
  full), `insta` (tool JSON outputs), `tempfile`, `assert_cmd` (CLI and stdio e2e speaking raw
  JSON-RPC lines), `criterion` benches for SC-001..003. Gate: `cargo fmt --check && cargo clippy
  --all-targets -- -D warnings && cargo test && cargo deny check bans`.
- **Rationale**: no rmcp client features needed in dev-dependencies; e2e talks the wire format.
