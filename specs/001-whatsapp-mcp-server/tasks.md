---

description: "Task list for wa-mcp — WhatsApp history for Claude over MCP"
---

# Tasks: wa-mcp — WhatsApp history for Claude over MCP

**Input**: Design documents from `specs/001-whatsapp-mcp-server/`

**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/ (mcp-tools.md, cli.md,
config.md), quickstart.md

**Tests**: Required (constitution IV). Every implementation task includes the tests for the
requirements it implements, in the test file it names; a task is done only when those tests pass
with the gate (`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test &&
cargo deny check bans`). Tests use the synthetic fixture only.

**Owner-run**: tasks marked **(owner-run)** touch the owner's real WhatsApp database or real
Claude apps. No automated agent runs them.

**Organization**: Tasks are grouped by user story; each story phase is independently testable.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies on incomplete tasks)
- **[Story]**: Which user story the task belongs to (US1–US6)

## Path Conventions

Single Cargo package at the repository root: `src/`, `tests/`, `benches/`, `examples/` (plan.md
Project Structure).

---

## Phase 1: Setup (Shared Infrastructure)

**Purpose**: Package skeleton so later tasks each own disjoint files

- [X] T001 Create the single Cargo package per plan.md: `Cargo.toml` (bin `wa-mcp`, edition 2024, `rust-version = "1.89"`, exactly the dependencies listed in plan.md Technical Context with `rmcp` `default-features = false`, dev-dependencies `proptest`, `insta` (json), `tempfile`, `assert_cmd`, `criterion`), `src/lib.rs`, `src/main.rs`, and every module file in plan.md's tree as a compiling stub. `src/cli/mod.rs` defines the full clap command surface from contracts/cli.md (all subcommands and flags) and dispatches each to `run(args)` in its own file (`src/cli/{doctor,sync,serve,install,query,config_cmd,purge}.rs`), each stub returning an "not implemented yet" error; `src/index/query/mod.rs` declares `chats`, `messages`, `search`, `context`, `contacts`, `stats`, `status`. Add `tests/cli_help.rs` asserting `wa-mcp --help` lists the eight commands.
- [X] T002 [P] Create `deny.toml` banning `reqwest`, `hyper`, `h2`, `ureq`, `isahc`, `curl`, `openssl`, `native-tls`, `rustls`, `axum`, `tower-http`, `tungstenite` (research.md R19) and checking advisories and licenses; add `scripts/gate.sh` running the four gate commands in order
- [ ] T003 [P] (owner-run) Milestone 0 schema recon: on a copy of the real `ChatStorage.sqlite`, capture `.schema` only (quickstart.md §8), compare with `src/source/mapping.rs`, and record corrections (names, optional set, type codes for `audio`/`call`) as a note on this task; no data leaves the owner's machine

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: Paths, config, time, index schema, row types, source mapping and the synthetic fixture

**⚠️ CRITICAL**: No user story work can begin until this phase is complete

- [X] T004 [P] Implement app paths in `src/cli/paths.rs`: app dir `$HOME/Library/Application Support/wa-mcp/` created with mode `0700`, a helper that creates files with mode `0600`, and paths for config, index, lock, audit and snapshot dirs (contracts/config.md layout; research.md R17); unit tests in the same file using a temp `$HOME` check the modes (FR-040)
- [X] T005 [P] Implement configuration in `src/cli/config.rs`: serde structs for every key in contracts/config.md with its default, unknown keys rejected with the key named, `limits` values clamped to at most 200 / 40000; unit tests for defaults, a full file, an unknown key, and clamping
- [X] T006 [P] Implement `src/index/time.rs`: Cocoa→Unix (`+ 978307200`), `to_iso(ts)` with `UtcOffset::local_offset_at` falling back to UTC, and parsing of `YYYY-MM-DD` (local midnight) or full ISO 8601 inputs (research.md R10; FR-025); `proptest` unit tests for round trips and the fixed epoch offset
- [X] T007 [P] Implement the index schema in `src/index/schema.rs` and open functions in `src/index/mod.rs`: DDL, FTS5 table and its insert/update/delete triggers, pragmas, `schema_version` check, `open_read_only` (`SQLITE_OPEN_READ_ONLY`) and `open_writer`, exactly as data-model.md Index (`meta.key`, `chat.kind`, `chat.name`, `message.kind`, `message.text`, `message.deleted`, `message.chat_id` cascade, `person.is_me`); unit tests: schema creates, FTS triggers keep `message_fts` in step on insert/update/delete, accent-insensitive match, read-only open rejects writes
- [X] T008 [P] Define the plain row types in `src/index/rows.rs`: `SourceChat`, `SourcePerson`, `SourceMessage`, `SyncBatch`, `Scope` (mode, exclude chats, exclude contacts, allow chats) per data-model.md "Rows handed from source to index" (research.md R7); no trait, no generics
- [X] T009 [P] Implement the source mapping in `src/source/mapping.rs`: every source table/column name, the required set (`ZWAMESSAGE.Z_PK`, `ZWAMESSAGE.ZCHATSESSION`, `ZWAMESSAGE.ZTEXT`, `ZWAMESSAGE.ZISFROMME`, `ZWAMESSAGE.ZMESSAGEDATE`, `ZWACHATSESSION.Z_PK`, `ZWACHATSESSION.ZCONTACTJID`, `ZWACHATSESSION.ZSESSIONTYPE`, `ZWACHATSESSION.ZPARTNERNAME`), the optional set and the type-code → `message.kind` table from data-model.md Source (FR-003, FR-007); unit tests for every listed code and an unknown code → `other`
- [X] T010 [P] Build the synthetic fixture generator in `tests/support/mod.rs` and `tests/support/fixture.rs`, plus `examples/make_fixture.rs` (includes it via `#[path]`): a WAL-mode `ChatStorage.sqlite` with the data-model.md Source tables, Cocoa timestamps, direct/group/broadcast chats, group members (one group message with no member record), media items, edits, deletions, every type code including an unknown one, Spanish and emoji text, configurable message count, options to drop optional columns or a required column, a `ContactsV2.sqlite` and a preferences plist with `OwnJabberID`; mutation helpers (insert, edit, delete for everyone, delete for me) for later property tests (research.md R20). A smoke test `tests/fixture_smoke.rs` builds 1,000 messages and opens them

**Checkpoint**: Foundation ready — user story work can begin

---

## Phase 3: User Story 1 - Build a local, searchable copy of my WhatsApp history (Priority: P1) 🎯 MVP

**Goal**: `doctor`, `sync` (full), `chats` and `search` work from the terminal against a snapshot

**Independent Test**: on the synthetic fixture, `doctor`, `sync`, `chats`, `search` show the
expected chats and hits, and the source files are byte-identical before and after (SC-004)

- [X] T011 [P] [US1] Implement `src/source/locate.rs`: try the three known locations in order (input §2.2), honour `source.path`, read `OwnJabberID` from the preferences plist when present (FR-001, FR-006); unit tests with a temp `$HOME` for each location, the override, and a missing plist
- [X] T012 [P] [US1] Implement `src/source/snapshot.rs`: private `snapshot-<pid>-<ts>/` dir (0700) in the app dir, copy `-wal`, main, `-shm` (whichever exist), open the copy read-only, `PRAGMA quick_check`, retry 3 times 2 s apart, delete on drop (FR-002; research.md R5); tests in `tests/source_snapshot.rs`: source and WAL SHA-256 unchanged after a snapshot (SC-004), cleanup on success and on error, and a concurrent writer thread never yields an inconsistent snapshot that passes the check
- [X] T013 [P] [US1] Implement the schema guard in `src/source/schema.rs` using `sqlite_master` and `PRAGMA table_info`: missing required items → typed error listing them; missing optional items → warnings (FR-003); tests in `tests/source_schema.rs` with fixtures missing a required column and missing optional columns
- [ ] T014 [US1] Implement `src/source/decode.rs`: build SELECTs from the columns that exist (NULL for missing optional ones), decode into `SyncBatch` with Cocoa→Unix times, group sender via `ZGROUPMEMBER` with `ZFROMJID` fallback (FR-005), name order address book → partner name → push name → phone (FR-006), type mapping and unknown-code warning counts (FR-007), media file name (basename only) and size (FR-008; data-model.md `message.media_name`, `message.media_size`), deleted-for-everyone flag, own JID; tests in `tests/source_decode.rs`. Depends on T009, T013
- [ ] T015 [US1] Implement full sync and scope in `src/index/sync.rs`: take the `index.lock` with `File::try_lock` (FR-013), resolve `Scope` (names/JIDs, a contact's direct chat only, allowlist, exclusion wins; data-model.md Validation "Scope"), write `index.db.new` from a `SyncBatch`, carry over retained text and kind of deleted messages from the previous index via `ATTACH` (FR-009; data-model.md `message.text`, `message.kind`, `message.deleted`), compute `chat.name`, `chat.msg_count`, `chat.last_msg_ts`, `person.name`, `person.phone`, `person.is_me`, write `meta`, rename over `index.db` (FR-012; research.md R8, R9); tests in `tests/sync_full.rs` feeding `SyncBatch` values directly: in-scope rows indexed, out-of-scope chats absent, carry-over, crash before rename leaves the old index, second concurrent sync refused
- [ ] T016 [US1] Implement `src/cli/sync.rs` (non-watch): locate → snapshot → schema guard → decode → `index::sync` full (or full when no index / schema_version differs), scope from config, summary output, exit codes 0/1/2/3/4 (FR-014; contracts/cli.md `sync`); tests in `tests/cli_sync.rs` running the binary against fixtures for each exit code and checking the source hash. Depends on T011–T015
- [ ] T017 [US1] Implement `src/cli/doctor.rs` per contracts/cli.md `doctor` (FR-027): the four checks with fixes, readability by plain file read, the layout check on a snapshot via `source::snapshot` and `source::schema` (never SQLite on the original; FR-002), Full Disk Access detection on permission denied, opening the Settings pane only when not under test (env flag); tests in `tests/cli_doctor.rs` for a missing database, an unreadable file (mode 000), a schema mismatch, a healthy setup, and source and WAL SHA-256 unchanged after `doctor`. Depends on T012, T013
- [X] T018 [P] [US1] Implement `src/index/chatref.rs`: resolve a chat id or name (exact case-insensitive, then unique prefix), returning candidates on no/ambiguous match (FR-023); unit tests
- [X] T019 [P] [US1] Implement `src/index/fts_query.rs`: words, `"phrases"`, `OR`, trailing `*`, everything else literal (FR-018; research.md R11); `proptest` unit test that no generated string yields an FTS5 syntax error against an in-memory FTS5 table
- [X] T020 [P] [US1] Implement `src/index/query/chats.rs` (FR-016): filters, archived default off, three sorts, keyset paging on the sort key + id; tests in `tests/query_chats.rs` incl. every chat exactly once across pages
- [ ] T021 [US1] Implement `src/index/query/search.rs` (FR-018): FTS5 `MATCH` with the escaped query, filters (chats via chatref, sender, dates, direction, kinds), rank by bm25 or date, `snippet(…, '[', ']', '…', 12)`, keyset paging on (rank|ts, id); tests in `tests/query_search.rs`: "reunion" matches "reunión", phrase, OR, prefix, stray punctuation, filters combine, each hit exactly once across pages in both rankings. Depends on T018, T019
- [ ] T022 [US1] Implement `src/cli/query.rs` (`chats`, `search`) with `comfy-table` or `--json` output using `index::time::to_iso` (FR-031); tests in `tests/cli_query.rs` against a synced fixture. Depends on T016, T020, T021

**Checkpoint**: US1 independently testable (quickstart.md §2)

---

## Phase 4: User Story 2 - Ask Claude to find something in my chats (Priority: P1)

**Goal**: `install` registers the server; Claude can search and read hits in context over stdio

**Independent Test**: an automated stdio MCP client against a fixture index runs the handshake,
`search_messages` and `get_message_context`; `install` merges Claude Desktop config with a backup

- [ ] T023 [P] [US2] Implement `src/mcp/cursor.rs`: `v1.<order>.<key>.<id>` encode/parse with a typed error (research.md R12); `proptest` round-trip and rejection unit tests
- [ ] T024 [P] [US2] Implement `src/mcp/page.rs`: the single `bound` function enforcing max items and max serialised characters, setting `truncated` and `next_cursor` (FR-038; research.md R13); unit tests at both limits and for an item larger than the char limit alone
- [ ] T025 [P] [US2] Define all tool parameter and output types in `src/mcp/types.rs` exactly as contracts/mcp-tools.md (shared types, seven tools' inputs/outputs, defaults and maxima), deriving `serde` and `rmcp::schemars::JsonSchema`, with `text`/`snippet` as dedicated fields (FR-037); unit tests that defaults and maxima apply and that every schema generates
- [ ] T026 [P] [US2] Implement `src/index/query/context.rs` (FR-019): N before/after the anchor in chronological order; tests in `tests/query_context.rs` incl. anchors at chat start/end and unknown id
- [ ] T027 [US2] Implement the server in `src/mcp/server.rs` and `src/mcp/mod.rs`: `#[tool_router]` with `search_messages` and `get_message_context`, `#[tool_handler(name = "wa-mcp", instructions = …)]` with the instruction text from contracts/mcp-tools.md, every tool description ending with the untrusted-data sentence (FR-037), queries in `spawn_blocking` on a fresh read-only connection (research.md R4), results through `page::bound`, errors per contracts/mcp-tools.md Errors with no outside paths (FR-026), and one audit JSON line per call to the handle passed in, with `query` hashed when `audit.hash_queries` (FR-039; research.md R14); `serve()` on a current-thread runtime over `rmcp::transport::stdio()`, logs to stderr only. Tests in `tests/tools_search.rs` calling the handler in-process: insta snapshots of both tools' JSON, truncation, error texts, audit lines without message text, hashed query, and a query through the read-only open on an index whose `-wal` and `-shm` files are absent. Depends on T021, T023–T026
- [ ] T028 [US2] Implement `src/cli/serve.rs`: build limits and audit handle (file 0600 from `cli::paths`) from config and call `mcp::serve` (FR-029 stdout rule); tests in `tests/e2e_serve.rs` spawning `wa-mcp serve` on a fixture index, sending raw JSON-RPC `initialize`, `tools/list`, `tools/call` for both tools, and asserting stdout holds only protocol frames. Depends on T027
- [ ] T029 [P] [US2] Implement `src/cli/install.rs` without `--launch-agent` per contracts/cli.md `install` (FR-030): notice and confirmation (`--yes`), default config creation, Claude Desktop merge with `.bak-<ts>` backup keeping other servers, malformed file left untouched, Claude Code command run or printed; tests in `tests/cli_install.rs` with a temp `$HOME` and a fake `claude` on PATH

**Checkpoint**: US1 + US2 = MVP (search through Claude)

---

## Phase 5: User Story 3 - Read and summarize a chat (Priority: P2)

**Goal**: `list_chats` and `get_chat_messages` over MCP

**Independent Test**: on the fixture index, both tools return expected rows; paging both ways
returns every message exactly once

- [ ] T030 [P] [US3] Implement `src/index/query/messages.rs` (FR-017, FR-024): one chat's messages, filters (dates, sender jid/name/"me", direction), `asc`/`desc`, keyset paging on (ts, id) in both directions; tests in `tests/query_messages.rs` incl. 1,000 messages paged both ways exactly once and ISO output via `to_iso` (FR-025)
- [ ] T031 [US3] Add `list_chats` and `get_chat_messages` to `src/mcp/server.rs` (chat refs via chatref with candidate errors, bounding, audit); tests in `tests/tools_chats.rs` (insta, ambiguous-name error, cursor continuation). Depends on T020, T027, T030

---

## Phase 6: User Story 4 - Control what Claude can see (Priority: P2)

**Goal**: scope settings, configuration view, purge, and the no-network / read-only guarantees

**Independent Test**: with one excluded chat and one excluded contact, the index and the CLI show
no trace of the excluded chat or the contact's direct chat; purge removes stored data

- [ ] T032 [P] [US4] Scope tests in `tests/privacy_scope.rs` driving `cli sync` on fixtures: exclude by name and by JID, excluded contact loses only the direct chat (group messages stay), allowlist, exclusion wins over allowlist, a newly excluded chat removed on the next sync, unknown scope name reported as a warning (FR-036; data-model.md Validation "Scope"). Tests only: do not edit `src/`; report a failing scope test so it is fixed against T015
- [ ] T033 [P] [US4] Implement `src/cli/config_cmd.rs` (FR-032) per contracts/cli.md `config`; tests in `tests/cli_config.rs`
- [ ] T034 [P] [US4] Implement `src/cli/purge.rs` (FR-033) per contracts/cli.md `purge`, keeping `config.toml`; tests in `tests/cli_purge.rs` incl. leftover snapshot dirs and refusal without confirmation
- [ ] T035 [US4] No-network and read-only tests in `tests/privacy_runtime.rs`: run `sync` and `serve` (with every tool call) under `sandbox-exec` with `(deny network*)` and assert success (FR-034, SC-006); assert `serve` leaves `index.db` byte-identical and never creates a writer (FR-029); assert app dir 0700 and every created file 0600 (FR-040). Depends on T028

---

## Phase 7: User Story 5 - Understand my messaging patterns (Priority: P3)

**Goal**: `list_contacts` and `get_stats` (with `group_by`)

**Independent Test**: on a fixture chat with known timestamps, stats match hand-computed values

- [ ] T036 [P] [US5] Implement `src/index/query/contacts.rs` (FR-020): people with at least one indexed message or direct chat, their indexed chats, name filter, paging (data-model.md Validation "list_contacts population"); tests in `tests/query_contacts.rs` incl. an excluded contact listed with group chats only
- [ ] T037 [P] [US5] Implement `src/index/query/stats.rs` (FR-021): counts, by_hour/by_weekday/by_month with `strftime(..., 'localtime')`, reply samples with `LAG` and the median in Rust, starters with the configured gap, `group_by` chat/contact top N with the contact attribution rule (contracts/mcp-tools.md `Stats`); tests in `tests/query_stats.rs` against a hand-built `SyncBatch` with known answers, run with `TZ` set to a fixed zone
- [ ] T038 [US5] Add `list_contacts` and `get_stats` to `src/mcp/server.rs`; tests in `tests/tools_stats.rs` (insta, bounding of grouped stats). Depends on T031, T036, T037

---

## Phase 8: User Story 6 - Keep the index fresh without thinking about it (Priority: P3)

**Goal**: incremental sync, freshness reporting, startup child sync, `--watch`, launch agent

**Independent Test**: after 1,000 inserts plus an edit and deletions, incremental equals full and
`get_sync_status` reports the new newest-message time

- [ ] T039 [US6] Implement incremental sync in `src/index/sync.rs` (FR-011, FR-009, FR-010, FR-015): upsert `Z_PK > high_water_pk` or within `reply_window_days`, keep stored text and kind on delete-for-everyone and set `message.deleted` (data-model.md state transitions), remove window rows gone from the source, refresh touched chats/people, update `meta`, one transaction; `src/cli/sync.rs` chooses incremental when an index exists; tests in `tests/sync_incremental.rs`: `proptest` sequences of fixture mutations where incremental equals full over the same previous index, retention, edit, delete-for-me, and crash mid-transaction. Depends on T015, T016
- [ ] T040 [P] [US6] Implement `src/index/query/status.rs` (FR-022): last sync, newest/oldest message, counts, index age, stored warnings; tests in `tests/query_status.rs`
- [ ] T041 [US6] Add `get_sync_status` to `src/mcp/server.rs` and the startup child sync to `src/mcp/mod.rs` (FR-029; research.md R16): stale and source readable → spawn `current_exe() sync` with stdin/stdout null, keep the `Child`, report a non-zero exit as a warning; tests in `tests/tools_status.rs` (stale index triggers a child; failing child reported; unreadable source → age warning, no child). Depends on T038, T040
- [ ] T042 [US6] Implement `sync --watch [--every]` in `src/cli/sync.rs` (FR-028): foreground loop, continues after a failed run; tests in `tests/cli_sync_watch.rs` with a short interval and a bounded number of iterations (test-only env limit). Depends on T039
- [ ] T043 [US6] Implement `install --launch-agent` in `src/cli/install.rs` (FR-030): plist with `ProgramArguments = [<abs path>, "sync"]`, `StartInterval = 900`, loaded with `launchctl bootstrap gui/<uid>` (skipped under a test env flag); tests in `tests/cli_install_agent.rs` parsing the written plist. Depends on T029

---

## Phase 9: Polish & Cross-Cutting Concerns

- [ ] T044 Exclusion across every surface in `tests/privacy_tools.rs`: with one excluded chat and one excluded contact, call all seven tools and `chats`/`search` and assert no trace (SC-005); extend `tests/e2e_serve.rs` to assert `tools/list` returns exactly the seven tools and one audit line per call. Depends on T035, T038, T041
- [ ] T045 [P] Benchmarks in `benches/search.rs` (SC-001: p95 < 200 ms on a 1M-message fixture) and `benches/sync.rs` (SC-002 full < 5 min, SC-003 incremental after 1,000 new < 5 s); record results in `specs/001-whatsapp-mcp-server/measurements.md` on the developer's Apple Silicon Mac; any optimisation needs these numbers first (constitution I). Depends on T021, T039
- [ ] T046 [P] Write `README.md`: what the tool does, Full Disk Access steps, `install`, scope config, privacy notice, FileVault recommendation, purge
- [ ] T047 Run quickstart.md §1–§6 on the epic branch and fix what fails. Depends on T044, T045
- [ ] T048 (owner-run) Real end to end (SC-007, SC-008): on the owner's Mac run `doctor` (all ok), `sync`, `install`, restart Claude Desktop, confirm the seven tools and ask the six sample questions (quickstart.md §7)

---

## Dependencies & Execution Order

### Phase Dependencies

- Setup (T001–T003) → Foundational (T004–T010) → user stories → Polish.
- T003 and T048 are owner-run and block nothing automated; T003's findings may add a follow-up
  task against `src/source/mapping.rs`.

### User Story Dependencies

- **US1 (P1)**: after Foundational. Internal order: T011/T012/T013 → T014 → T015 → T016 → T022;
  T017 after T012, T013; T018–T020 parallel; T021 after T018, T019.
- **US2 (P1)**: after US1's T021 (search) — T023–T026 parallel, then T027 → T028; T029 parallel.
- **US3 (P2)**: T030 after Foundational; T031 after T027.
- **US4 (P2)**: T032–T034 after US1; T035 after T028.
- **US5 (P3)**: T036, T037 after Foundational; T038 after T031.
- **US6 (P3)**: T039 after T016; T040 after Foundational; T041 after T038; T042 after T039; T043
  after T029.

`src/mcp/server.rs` is edited in order T027 → T031 → T038 → T041; `src/index/sync.rs` T015 → T039;
`src/cli/sync.rs` T016 → T039 → T042; `src/cli/install.rs` T029 → T043. Never run two tasks that
edit the same file at once.

### Parallel Opportunities

- Foundational: T004–T010 all touch different files.
- US1: T011, T012, T013, T018, T019, T020 together; then T014 and T017 together.
- US2: T023, T024, T025, T026, T029 together.
- Across stories: T030, T036, T037, T040 (query files) can run alongside US1/US2 work once
  Foundational is done.

## Parallel Example: User Story 1

```text
T011 source/locate.rs   T012 source/snapshot.rs   T013 source/schema.rs
T018 index/chatref.rs   T019 index/fts_query.rs   T020 index/query/chats.rs
(then T017 cli/doctor.rs alongside T014 source/decode.rs)
```

## Implementation Strategy

### MVP First (US1 + US2)

1. Setup and Foundational.
2. US1: index from the terminal (quickstart.md §2).
3. US2: search through Claude (quickstart.md §3).
4. Stop and validate: the owner can run T048's search questions.

### Incremental Delivery

US3 (read chats) → US4 (privacy controls and guarantees) → US5 (stats) → US6 (freshness) →
Polish (cross-surface privacy test, benchmarks, README, quickstart run).
