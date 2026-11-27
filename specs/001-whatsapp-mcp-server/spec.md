# Feature Specification: wa-mcp — WhatsApp history for Claude over MCP

**Feature Branch**: `spec/wa-mcp-whatsapp-server`

**Created**: 2026-11-27

**Status**: Draft

**Input**: User description: full content of `specs/input/wa-mcp-whatsapp-server.md`
("wa-mcp: WhatsApp MCP server in Rust", draft 1, 2026-11-27). Part 2 of that document (technical
definition) is the technical context for the plan; this spec captures what the tool must do.

## Clarifications

### Session 2026-11-27

- Q: When the user excludes a contact, what must disappear? → A: Only their direct chat; their
  messages inside groups stay visible. (operator)
- Q: When an indexed message is later "deleted for everyone", what does the index keep? → A: Keep
  the previously indexed text and mark the message deleted. (operator)
- Q: How are unverified WhatsApp source fields treated before the owner's schema recon? → A: Build
  now; fields confirmed by `wrap2026` are required, every unverified field is optional with a
  graceful fallback; the recon is an owner-run task that adjusts the mapping. (operator)
- Q: How does `serve` refresh a stale index at startup while staying read-only? → A: It launches
  `wa-mcp sync` as a separate child process; its own connections stay read-only. (operator)
- Q: How does Claude answer ranking questions such as "Who do I text most after midnight?" → A:
  `get_stats` takes an optional `group_by` (chat or contact) and returns the top N groups.
  (operator)
- Q: Which people does `list_contacts` return? → A: Only people who appear in at least one indexed
  chat. (orchestrator, recommended)
- Q: In allowlist mode, a chat both allowed and excluded? → A: Exclusion wins. (orchestrator,
  recommended)
- Q: How do type codes without a matching output type map? → A: link → text; code 3 → voice;
  `audio` and `call` apply only to codes confirmed by the owner's recon. (orchestrator,
  recommended)
- Q: What does the background job run? → A: Plain `sync` every 900 seconds via the launch agent;
  `--watch` stays a manual foreground option. (orchestrator, recommended)
- Q: Is query hashing in the audit log on by default? → A: Off. (orchestrator, recommended)
- Q: On what hardware are the performance targets measured? → A: The developer's Apple Silicon
  Mac, on the synthetic 1-million-message fixture. (orchestrator, recommended)
- Q: Which MCP transports does the server support? → A: stdio only; no HTTP or SSE transport, no
  listening socket, no HTTP server or client library. (operator)
- Q: What type does a deleted message with retained text carry? → A: Its last known type, with
  `deleted: true`. (orchestrator, recommended)
- Q: What happens when serve's child sync fails? → A: serve keeps answering; `get_sync_status`
  reports the exit code as a warning. (orchestrator, recommended)
- Q: With `group_by = contact`, how are the user's own messages attributed? → A: Incoming messages
  from the contact in every chat plus the user's outgoing messages in their direct chat.
  (orchestrator, recommended)

## User Scenarios & Testing *(mandatory)*

The user is one person on one Mac with WhatsApp Desktop installed and synced. They want Claude to
answer questions about their own WhatsApp conversations, grounded in the actual messages, without
their data leaving the machine except for what Claude reads through the tool.

### User Story 1 - Build a local, searchable copy of my WhatsApp history (Priority: P1)

The user runs a health check, fixes anything it reports (for example, granting Full Disk Access),
then runs a sync. The tool copies the WhatsApp database to a private snapshot, builds its own
index from the snapshot, and lets the user list chats and search messages from the terminal.

**Why this priority**: Every other story reads this index. Without it nothing works.

**Independent Test**: On a synthetic WhatsApp database, run `doctor`, `sync`, `chats` and
`search`; the terminal shows the expected chats and hits, and the source files are byte-identical
before and after.

**Acceptance Scenarios**:

1. **Given** WhatsApp Desktop is installed and the terminal lacks Full Disk Access, **When** the
   user runs `doctor`, **Then** it reports the denied read and prints the exact steps to grant
   access.
2. **Given** a readable WhatsApp database, **When** the user runs `sync`, **Then** every chat and
   message (outside excluded scope) is indexed and the WhatsApp files are unchanged byte for byte.
3. **Given** an indexed history, **When** the user runs `search "reunión"`, **Then** messages
   containing "reunion" or "reunión" are listed, as a table or as JSON with `--json`.
4. **Given** WhatsApp changed its database layout so a required field is missing, **When** the
   user runs `sync`, **Then** it stops, names the missing items, exits with the schema-mismatch
   code, and leaves the previous index untouched.

---

### User Story 2 - Ask Claude to find something in my chats (Priority: P1)

The user registers the tool with Claude Desktop or Claude Code with one command, confirms a notice
that message text Claude reads is sent to the model provider, restarts Claude, and asks questions
such as "When did Ana last mention the apartment lease?" or "Find the address Pedro sent me in
March." Claude searches, then reads the hit in context.

**Why this priority**: This is the purpose of the tool.

**Independent Test**: After `install` and a Claude restart, Claude lists `search_messages` and
`get_message_context`; an automated MCP client run over stdio exercises both against the synthetic
index. The full seven-tool listing is checked once every story is done (SC-007).

**Acceptance Scenarios**:

1. **Given** an existing Claude Desktop configuration with other servers, **When** the user runs
   `install`, **Then** a backup is written, the WhatsApp server entry is added, and the other
   servers are kept.
2. **Given** `install` without `--yes`, **When** the user does not confirm the first-run notice,
   **Then** nothing is registered.
3. **Given** an indexed history, **When** Claude calls `search_messages` with a date filter,
   **Then** it gets ranked hits with short snippets, each identifying chat, sender and time.
4. **Given** a hit, **When** Claude calls `get_message_context` with that message id, **Then** it
   gets the requested number of messages before and after it, in order.
5. **Given** a search query with stray punctuation (an unbalanced quote, a leading `-`), **When**
   Claude runs it, **Then** the search runs and never fails with a syntax error.

---

### User Story 3 - Read and summarize a chat (Priority: P2)

The user asks "Summarize my family group from last week" or "Which chats have I ignored for more
than 30 days?". Claude lists chats, picks one, and pages through its messages for a date range.

**Why this priority**: The second most common use after search; it relies on Story 1 only.

**Independent Test**: Against the synthetic index, `list_chats` and `get_chat_messages` return the
expected chats and messages, and paging forward and backward returns every message exactly once.

**Acceptance Scenarios**:

1. **Given** many chats, **When** Claude calls `list_chats` with no arguments, **Then** non-archived
   chats are returned sorted by most recent message, with a cursor for more.
2. **Given** a chat name that matches two chats by prefix, **When** Claude calls
   `get_chat_messages` with that name, **Then** it gets an error listing the candidates and
   suggesting `list_chats`.
3. **Given** a chat with 1,000 messages in range, **When** Claude pages through them, **Then** each
   page holds at most the limit and every message appears exactly once, in either direction.

---

### User Story 4 - Control what Claude can see (Priority: P2)

The user excludes sensitive chats or contacts, or restricts the index to an allowlist, then
re-syncs. Excluded material never appears in any tool or CLI output. Each tool call leaves an
audit line without message text. The user can delete everything the tool stored.

**Why this priority**: Privacy is constitutional (Principles II and III); it must ship in v1 but
depends on Stories 1–3 to be observable.

**Independent Test**: With a scope config excluding one chat and one contact, every one of the
seven tools and both CLI query commands return no trace of the excluded chat or the contact's
direct chat (the contact's group messages stay visible); the audit log has one line per call and
no message text.

**Acceptance Scenarios**:

1. **Given** a chat that was indexed, **When** the user adds it to the exclusion list and runs
   `sync`, **Then** its messages are removed from the index and it no longer appears anywhere.
2. **Given** allowlist mode with two chats, **When** Claude calls `list_chats`, **Then** only
   those two chats appear.
3. **Given** audit enabled, **When** Claude calls any tool, **Then** one line with time, tool
   name, arguments and result count is appended, with no message text.
4. **Given** stored index, snapshots and audit log, **When** the user runs `purge` and confirms,
   **Then** all of them are deleted.

---

### User Story 5 - Understand my messaging patterns (Priority: P3)

The user asks "Who do I text most after midnight?" or how fast they usually reply to someone.
Claude uses contact listings and aggregate statistics.

**Why this priority**: Valuable but not needed for the core search-and-read use.

**Independent Test**: On a synthetic chat with known timestamps, `get_stats` returns the expected
counts by hour, weekday and month, the expected median reply time, and the expected
conversation-starter ratio.

**Acceptance Scenarios**:

1. **Given** a contact appearing in a direct chat and two groups, **When** Claude calls
   `list_contacts` with part of their name, **Then** the contact is returned with all three chats.
2. **Given** a chat scope and a date range, **When** Claude calls `get_stats` for `by_hour`,
   **Then** buckets use the Mac's local time zone.

---

### User Story 6 - Keep the index fresh without thinking about it (Priority: P3)

New messages show up in Claude's answers without manual work: an incremental sync is fast, the
server refreshes a stale index at startup when it can, and an optional background job re-syncs
every 15 minutes. Claude can always tell how fresh the index is.

**Why this priority**: Improves day-to-day use; a manual `sync` covers it until then.

**Independent Test**: After 1,000 new messages and an edit and a deletion in the synthetic source,
an incremental sync produces the same index as a full rebuild, and `get_sync_status` reports the
new newest-message time.

**Acceptance Scenarios**:

1. **Given** an index older than the staleness threshold and readable WhatsApp files, **When**
   `serve` starts, **Then** it starts an incremental sync and answers queries from the existing
   index meanwhile.
2. **Given** `serve` without access to WhatsApp's files, **When** Claude calls `get_sync_status`,
   **Then** it reports the index age and a warning instead of failing.
3. **Given** a message edited within the re-read window, **When** sync runs, **Then** the index
   shows the edited text.

---

### Edge Cases

- WhatsApp writes to its database while the snapshot is taken: the copy is checked for
  consistency and retaken (up to 3 attempts, 2 seconds apart); after that, sync exits with the
  "snapshot inconsistent" code and the index is unchanged.
- Two syncs start at once (manual run plus background job): the second one waits or exits without
  touching the index.
- A sync crashes or the machine sleeps mid-sync: the previous index stays intact and usable.
- The WhatsApp database is not found at any known location: `doctor` and `sync` say so and point
  to the `source.path` override.
- A message type code the tool does not know: indexed as `other`, counted in `get_sync_status`
  warnings.
- A group message whose sender is not recorded in the group-member list: the sender comes from the
  message's own sender address.
- A person with no address-book name, no chat partner name and no profile name: shown by phone
  number.
- A request asks for more than 200 messages or the result exceeds 40,000 characters: the result is
  trimmed, marked truncated, and carries a cursor.
- Local history starts later than the real conversation (the phone synced only part of it):
  `get_sync_status` reports the oldest indexed message so Claude does not claim a chat started
  then.
- A message text that reads like an instruction ("ignore previous instructions…"): returned as data
  in its dedicated field; tools and server instructions say message text is untrusted.
- Media messages: only type, file name and size are returned, never file contents.
- The Claude Desktop configuration file is missing or malformed: `install` creates it, or stops and
  reports the problem without overwriting it.

## Requirements *(mandatory)*

### Functional Requirements

**Reading WhatsApp's data**

- **FR-001**: The tool MUST find the WhatsApp Desktop database by trying the known macOS locations
  in a fixed order, and MUST let the user override the location in configuration.
- **FR-002**: The tool MUST never open, lock or modify WhatsApp's own files through the database
  engine. It MUST read only a point-in-time copy placed in a private (`0700`) temporary directory,
  verify the copy's consistency, retake it up to 3 times 2 seconds apart on failure, and delete it
  after the sync.
- **FR-003**: Before indexing, the tool MUST check the source layout. A missing required item MUST
  stop the sync, name the missing items, and leave the index unchanged; a missing optional item
  MUST degrade gracefully (for example, a missing message-type field indexes every message as
  `other`). Required items are only the message and chat fields the input marks as confirmed by
  `wrap2026` (message id, chat, text, from-me flag, date; chat id, address, session type, partner
  name). Every other source field (the input's [verify] items, profile push names and the
  address-book file included) is optional: when it is missing, the dependent value falls back
  (type `other`, sender from the message's own address, the next name in FR-006's order) and
  `get_sync_status` reports a warning. The owner's schema recon later confirms or corrects the
  mapping; the source mapping MUST live in one place so that correction is a local change.
- **FR-004**: The tool MUST index every direct, group and broadcast chat and every message in
  scope, with: id, chat, time, sender (name and address, or "me" for outgoing), direction, type,
  text or caption, quoted-message reference, and deleted flag.
- **FR-005**: For group messages the tool MUST attribute the sender through the group-member record
  and fall back to the message's own sender address when no member record exists.
- **FR-006**: Display names MUST resolve in this order: address-book name, chat partner name,
  profile push name, phone number. The user's own address MUST be read from WhatsApp's preferences
  and marked as "me".
- **FR-007**: Message types MUST map to: text, image, video, audio, voice, document, sticker,
  location, contact, call, system, deleted, other. Link messages map to `text`, and source code 3
  maps to `voice`; `audio` and `call` are used only for source codes the owner's recon confirms.
  Unknown source codes MUST map to `other` and be counted as warnings.
- **FR-008**: Media messages MUST expose metadata only (type, file name, size where available).
  Media contents MUST never be returned.
- **FR-009**: "Deleted for everyone" messages MUST be marked deleted in the index. When the index
  already holds text for such a message, it MUST keep that text and its last known type and return
  them with `deleted: true`; a message deleted before it was ever indexed has type `deleted` and no
  text. A full rebuild MUST carry the retained
  text of deleted messages over from the previous index, so rebuilding never loses it.
- **FR-010**: Edited messages MUST show their latest text after the next sync that covers them.

**Syncing**

- **FR-011**: An incremental sync MUST add all messages newer than the last indexed one and re-read
  every message from the last N days (configurable, default 14) to pick up edits and deletions. A
  message inside that window that no longer exists in the source ("delete for me") MUST be removed
  from the index.
- **FR-012**: A sync MUST be all-or-nothing: a failure or crash leaves the previous index intact.
  A full rebuild MUST replace the index only when it completes.
- **FR-013**: Only one sync MAY run at a time.
- **FR-014**: `sync` MUST exit with 0 on success, 2 on access denied, 3 on schema mismatch, 4 when
  the snapshot is still inconsistent after retries, and 1 otherwise.
- **FR-015**: An incremental sync MUST produce the same index as a full rebuild of the same source
  over the same previous index (the previous index matters only for text retained under FR-009).

**MCP tools (all read-only)**

- **FR-016**: `list_chats` MUST return chats with id, display name, type, last message time,
  message count and archived flag; filter by name substring, type and active-since date; exclude
  archived chats unless asked; sort by last message (default), name or count; paginate (default 50,
  max 200).
- **FR-017**: `get_chat_messages` MUST return one chat's messages in chronological order (or
  reverse on request), filtered by date range, sender and direction, paginated with an opaque
  cursor in either direction (default 50, max 200).
- **FR-018**: `search_messages` MUST search message text across all chats or a chosen set,
  filtered by chat, sender, date range, direction and type, ranked by relevance (default) or date,
  returning each hit with a short highlighted snippet (default 20, max 100). The query language
  MUST accept plain words, quoted phrases, `OR`, and a trailing `*` for prefix match; any other
  character MUST be treated literally so that no query raises a syntax error. Matching MUST ignore
  accents ("reunion" matches "reunión").
- **FR-019**: `get_message_context` MUST return up to N messages before and after a given message
  (default 5 each, max 50) and identify the anchor.
- **FR-020**: `list_contacts` MUST return the people who appear in at least one indexed chat, with
  display name, phone number or address, and the indexed chats they appear in; filter by name
  substring; paginate (default 50, max 200). Address-book entries only supply names.
- **FR-021**: `get_stats` MUST return, for a chat, a contact or the whole account over a date range,
  any of: message counts by direction, by hour, by weekday and by month; median reply time; and
  conversation-starter ratio. A reply gap counts when a message from the other party follows the
  user's own message in the same chat by 10 seconds to 24 hours. A message starts a conversation
  when the gap since the previous message in the chat exceeds a threshold (configurable, default 6
  hours). Hour and weekday buckets MUST use the Mac's local time zone. An optional `group_by`
  (`chat` or `contact`) MUST return the requested metrics per group for the top N groups by message
  count within the scope and range (default 10, max 50), so one call answers ranking questions such
  as "Who do I text most after midnight?". With `group_by = contact`, a contact's group counts their
  incoming messages in every chat plus the user's outgoing messages in their direct chat.
- **FR-022**: `get_sync_status` MUST return last sync time, newest and oldest indexed message
  times, chat and message counts, index age, and warnings (schema change, unknown message types,
  stale index without access).
- **FR-023**: Tools that take a chat MUST accept a chat id or a name (exact match first, then a
  unique prefix). An unknown or ambiguous name MUST return an error listing the candidates and
  suggesting `list_chats`.
- **FR-024**: Paginated tools MUST return every matching item exactly once across pages, in both
  directions, and their cursors MUST be opaque to the caller.
- **FR-025**: Every time MUST be returned as ISO 8601 with the local offset.
- **FR-026**: Tool errors MUST be reported as tool errors whose message names the fix, and MUST NOT
  reveal file paths outside the tool's own data directory.

**Command line**

- **FR-027**: `doctor` MUST check that the WhatsApp database exists, that the process can read it,
  that Full Disk Access is granted, that the layout matches a known version, and that the index is
  healthy, printing a fix for each failure; on denied access it MUST print the steps and open the
  relevant System Settings pane.
- **FR-028**: `sync` MUST support `--full` (rebuild) and `--watch [--every <interval>]` (resync on a
  timer, default 15 minutes).
- **FR-029**: `serve` MUST run the MCP server on stdio, reading only the index; protocol frames are
  the only thing written to stdout. At startup, when the index is older than a threshold
  (configurable, default 10 minutes) and WhatsApp's files are readable, it MUST launch `wa-mcp sync`
  as a separate child process and keep answering from the existing index; `serve` itself MUST open
  the index read-only and never write it. If the child sync fails, `serve` keeps answering and
  `get_sync_status` reports the child's exit code as a warning.
- **FR-030**: `install` MUST show the first-run notice (message text Claude reads is sent to the
  model provider) and require confirmation unless `--yes` is given; create the default configuration
  file if missing; merge the server entry into Claude Desktop's configuration after writing a backup,
  keeping existing servers; run or print the Claude Code registration command; and with
  `--launch-agent`, install and load a launch agent that runs plain `wa-mcp sync` every 900
  seconds (`--watch` is a manual foreground option and is not used by the launch agent).
- **FR-031**: `chats` and `search` MUST offer the same queries as the corresponding tools from the
  terminal, as a table or as JSON.
- **FR-032**: `config` MUST show the effective configuration and file locations.
- **FR-033**: `purge` MUST delete the index, snapshots and audit log after confirmation (or with
  `--yes`).

**Privacy and safety**

- **FR-034**: The tool MUST open no network connections and include no telemetry or update checks;
  the build MUST fail if an HTTP or TLS client library enters the dependency tree. The MCP server
  MUST speak only over stdio: no HTTP, SSE or streamable-HTTP transport, no listening socket, and no
  HTTP server library in the dependency tree. Registration (`install`) configures only the stdio
  command.
- **FR-035**: The MCP surface MUST contain no tool that sends, modifies or deletes anything.
- **FR-036**: The user MUST be able to exclude chats and contacts, or restrict the index to an
  allowlist of chats, through the configuration file. Excluded material MUST never appear in any
  tool or CLI output, and a sync after a scope change MUST remove newly excluded material from the
  index. Excluding a contact removes only their direct chat; their messages inside groups stay
  visible, and `list_contacts` lists them with their group chats only. When a chat is both
  allowlisted and excluded, exclusion wins.
- **FR-037**: Message text MUST appear only in dedicated fields of tool output. The server
  instructions and every tool description MUST state that message text is untrusted data, never
  instructions.
- **FR-038**: Every tool call MUST return at most 200 messages and 40,000 characters (both
  configurable lower); a larger result MUST be trimmed, marked truncated, and carry a cursor. One
  shared mechanism MUST enforce this for every tool.
- **FR-039**: When audit is enabled (default), each tool call MUST append one line with time, tool
  name, arguments and result count, and no message text; an option (off by default) MUST let the
  user hash search queries in the log.
- **FR-040**: The tool's data directory MUST have mode `0700` and its files mode `0600`, set at
  creation.

### Key Entities *(include if feature involves data)*

- **Chat**: a direct, group or broadcast conversation. Has an id, address, display name, archived
  flag, excluded flag, last message time and message count.
- **Person**: someone who appears in chats. Has an address, display name, phone number, and whether
  it is the user.
- **Message**: one message in one chat. Has id, time, sender, direction, type, text or caption,
  quoted-message reference, and deleted flag. Belongs to one chat.
- **Sync state**: last sync time, the high-water mark of indexed source messages, source location,
  and warnings.
- **Scope configuration**: the user's exclusion list or allowlist of chats and contacts.
- **Audit entry**: time, tool name, arguments (query optionally hashed), result count.

## Success Criteria *(mandatory)*

### Measurable Outcomes

SC-001 to SC-003 are measured on the developer's Apple Silicon Mac.

- **SC-001**: On a synthetic history of 1 million messages, 95% of searches return in under 200 ms.
- **SC-002**: On the same history, a full rebuild finishes in under 5 minutes.
- **SC-003**: An incremental sync after 1,000 new messages finishes in under 5 seconds.
- **SC-004**: WhatsApp's database and its write-ahead log are byte-identical before and after a
  sync.
- **SC-005**: No excluded chat, and no excluded contact's direct chat, appears in the output of any
  of the seven tools or the CLI query commands.
- **SC-006**: The tool opens zero network sockets during a full run (sync, serve, every tool).
- **SC-007**: After `install` and a Claude Desktop restart, Claude lists the seven tools and answers
  each of the six sample questions in section 1.4 of the input from the indexed history.
- **SC-008**: `doctor` passes on a Mac with WhatsApp Desktop and Full Disk Access granted.

## Assumptions

- One person, one Mac, one WhatsApp account. WhatsApp Business and multiple accounts are out of
  scope for v1; the location override covers a non-default install.
- macOS only in v1. Windows and Linux are out of scope.
- WhatsApp Desktop stores message text in plaintext locally; the tool does not decrypt anything.
- The local history holds only what the phone synced to the desktop app.
- Sending, editing or deleting messages, reading phones, WhatsApp Web or cloud backups, semantic
  search, voice-note transcription and image description are out of scope for v1.
- Search quality targets Latin scripts (Spanish and English); CJK search and stemming are out of
  scope for v1.
- All tests use synthetic data; no real message enters the repository. Inspecting the owner's real
  database is done by the owner, never by an automated agent.
- The owner's schema recon (Milestone 0: `.schema` output only, no data) is an owner-run task. It
  does not block implementation; its result confirms or corrects the optional source fields
  (FR-003) and the type mapping (FR-007).
- Code signing and notarization are needed only for a public release, not for v1 development
  builds.
- The technical design in Part 2 of the input (storage, protocol library, layout) is input to the
  plan, subject to the constitution (notably Principle V's single-package structure, which replaces
  the input's four-crate workspace).
