# Feature Specification: wame-tray, a menu-bar companion for the wame CLI

**Feature Branch**: `spec/wame-tray`

**Created**: 2026-11-28

**Status**: Draft

**Input**: User description: the approved plan in `specs/input/wame-tray.md`. In short: a native macOS
menu-bar (tray) app that triggers the `wame` CLI, built in this repository, which becomes a two-package
workspace. It also adds a `wame status` command the tray reads.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - See index freshness at a glance (Priority: P1)

The owner keeps wame running for Claude. They want to know, without opening a terminal, whether the
message index is current: when it last synced, and how many chats and messages it holds. They start the
menu-bar app once from a terminal. From then on a small icon in the menu bar opens a menu whose first
line states the index status in plain words.

**Why this priority**: knowing whether the index is stale is the main reason to have the app at all,
and it needs only read access to the index.

**Independent Test**: build an index from the synthetic fixture, start the app with the wame binary it
should use, open the menu and read the status line. Or run the status logic against a fake wame binary
that prints known output.

**Acceptance Scenarios**:

1. **Given** a built index last synced 12 minutes ago with 40 chats and 1,200 messages, **When** the owner
   opens the menu, **Then** the first line reads "Last sync 12 min ago · 40 chats · 1,200 messages" (or
   the same facts in that order).
2. **Given** no index has been built, **When** the owner opens the menu, **Then** the status line reads
   "Index not built" and the sync actions stay available.
3. **Given** the wame binary cannot be found, **When** the app starts, **Then** the status line says wame
   was not found and how to point the app at it, and every action that needs wame is disabled.
4. **Given** the app has been open for a while, **When** a minute passes or an action finishes, **Then**
   the status line refreshes without the owner doing anything.
5. **Given** the app is running, **Then** it shows no Dock icon and no window, only the menu-bar icon.

---

### User Story 2 - Check status from the terminal (Priority: P1)

The owner, or a script, wants the same freshness facts from the command line, both as readable text and
as machine-readable output. `wame status` provides this, and the menu-bar app is built on it.

**Why this priority**: the tray depends on it, and it is useful on its own to anyone running the CLI.

**Independent Test**: run `wame status` and `wame status --json` against a fixture index and against a
missing index, and check the output and exit codes.

**Acceptance Scenarios**:

1. **Given** a built index, **When** the owner runs `wame status`, **Then** it prints the last sync time
   with its age, the newest and oldest message times, the chat and message counts, and one line per
   stored warning, and exits 0.
2. **Given** a built index, **When** the owner runs `wame status --json`, **Then** it prints exactly one
   JSON object with the same fields and field names as the MCP `get_sync_status` result, and exits 0.
3. **Given** no index, or an empty index file, **When** the owner runs either form, **Then** it exits
   non-zero and prints "The index has not been built yet. Run: wame sync" on stderr.
4. **Given** an index in an older format, **When** the owner runs either form, **Then** it exits non-zero
   with the existing "older than this version" message.

---

### User Story 3 - Sync from the menu (Priority: P2)

The owner notices the index is stale and wants to refresh it from the menu: a normal (incremental) sync,
or a full rebuild when something looks wrong.

**Why this priority**: it is the main action, but it depends on Story 1's status display to be useful.

**Independent Test**: point the app's job runner at a fake wame binary that simulates success, a busy
lock, a missing index and failure, and check the resulting states and menu text.

**Acceptance Scenarios**:

1. **Given** the app is idle, **When** the owner chooses "Sync now", **Then** the outcome line shows
   "Syncing…", both sync actions and the doctor action are disabled until it finishes, and the status
   line then shows the refreshed counts.
2. **Given** the app is idle, **When** the owner chooses "Full resync", **Then** it behaves as above but
   runs a full rebuild.
3. **Given** another sync is already running (for example the background agent), **When** the owner
   chooses either sync action, **Then** the outcome line says a sync is already running, not that
   something failed.
4. **Given** the sync fails for any other reason, **When** it finishes, **Then** the outcome line shows
   the first line of the error, and it stays there across refreshes until the next action starts.
5. **Given** a sync is running, **When** the owner opens the menu, **Then** the menu still responds
   immediately.

---

### User Story 4 - Check health from the menu (Priority: P3)

When something looks wrong, the owner runs the health check from the menu and sees which checks pass and
which fail, with advice that fits how the app was launched.

**Why this priority**: diagnostic; less frequent than sync.

**Independent Test**: feed the app recorded doctor output (all ok; a readable failure) through the fake
binary and check the summary and detail lines.

**Acceptance Scenarios**:

1. **Given** every check passes, **When** the owner chooses "Run doctor", **Then** the outcome line shows
   an "all checks ok" summary.
2. **Given** one or more checks fail, **Then** the summary names how many failed, and each failure
   appears as its own read-only menu line with its detail.
3. **Given** the readable (Full Disk Access) check fails, **Then** the advice tells the owner to grant
   Full Disk Access to the app that launched wame-tray, not to "the terminal app that launched wame".

---

### User Story 5 - Convenience actions (Priority: P3)

The owner can open wame's data folder in Finder from the menu, and quit the app.

**Acceptance Scenarios**:

1. **Given** the app is running, **When** the owner chooses "Open data folder", **Then** Finder opens the
   folder that holds wame's configuration and index, as reported by wame itself.
2. **Given** a sync is running, **When** the owner chooses "Quit", **Then** the app exits and the sync is
   allowed to finish.

---

### User Story 6 - Maintainer: the CLI build is unaffected (Priority: P1)

A maintainer who works only on the CLI and MCP server builds, tests and runs `wame` exactly as before,
with the same commands and the same minimum Rust version. The menu-bar app's GUI dependencies never
enter the CLI's build.

**Why this priority**: the constitution allows the split only on this condition.

**Independent Test**: from the repository root, the existing build, run and example commands in the
README still work unchanged. The CLI package's dependency tree contains no GUI crate. The project gate
passes for the whole workspace.

**Acceptance Scenarios**:

1. **Given** the reorganized repository, **When** a maintainer runs the README's existing commands
   (`cargo build --release`, `cargo run -- sync`, `cargo run --example make_fixture`), **Then** they
   behave as before and build only the CLI.
2. **Given** the reorganized repository, **When** the gate runs, **Then** formatting, lints, all tests of
   both packages, the dependency-ban check and the license check all pass.
3. **Given** the CLI package, **When** its dependency tree is listed, **Then** it is unchanged from before
   the reorganization apart from path moves.

### Edge Cases

- The wame binary is found in several places: the explicit override wins, then the copy next to the
  app, then the first one on PATH.
- The launch environment has a minimal PATH (for example a future login item): the app still finds a
  wame next to itself; otherwise it shows the "not found" state.
- `wame status --json` prints something unparseable (a version mismatch): the status line shows a
  short "unexpected output from wame" message, and the app keeps running.
- The index is older than the current format: the status line shows the CLI's own message.
- A job outlives the refresh tick: a refresh never starts a second job and never overlaps a running sync.
- The owner closes the terminal that launched the app: behaviour is to be confirmed by hand before the
  README promises anything (see Assumptions).

## Clarifications

### Session 2026-11-28

- Q: Should the Full Disk Access pane still open automatically when doctor runs from the tray? → A: Yes;
  the CLI opens it as today and the tray adds its own advice line (fable, on the owner's behalf)
- Q: Where is the last action's outcome shown? → A: On a second read-only line that persists until the
  next action; the status line always shows the latest index status (fable, on the owner's behalf)
- Q: Does the tray ever sync on its own? → A: No; only on click; automatic syncing stays with the launch
  agent (fable, on the owner's behalf)
- Q: Is "Run doctor" enabled during a sync? → A: No; one action at a time (orchestrator, recommended)
- Q: Do scheduled refreshes run during a job? → A: No; skipped, with one refresh after the job
  (orchestrator, recommended)
- Q: How are counts formatted? → A: With thousands separators (1,200) (orchestrator, recommended)
- Q: What time format does `wame status` use? → A: The stored ISO time plus its age (orchestrator,
  recommended)

## Requirements *(mandatory)*

### Functional Requirements

**Workspace (maintainers)**

- **FR-001**: The repository MUST be a workspace of exactly two packages: the existing CLI package,
  moved unchanged, and the new menu-bar package.
- **FR-002**: The workspace's default build, run and test targets MUST be the CLI package, so existing
  commands keep their meaning.
- **FR-003**: The CLI package MUST keep its current minimum Rust version (1.89). The menu-bar package
  MAY require a newer one.
- **FR-004**: The project gate MUST cover both packages and MUST include the license check alongside the
  existing dependency-ban check.
- **FR-005**: The dependency checks MUST evaluate macOS targets only.
- **FR-006**: Benchmark scratch data MUST stay inside the ignored build directory after the move.

**`wame status` (CLI)**

- **FR-010**: The CLI MUST offer a `status` command that prints the last sync time (the stored ISO time
  followed by its age, for example "(12 min ago)"), the newest and oldest message times, the chat and
  message counts, and the stored warnings.
- **FR-011**: `status --json` MUST print exactly one JSON object whose fields and names match the MCP
  `get_sync_status` result, so the two cannot drift. Server-only runtime warnings are not included.
- **FR-012**: When the index is missing or empty, `status` MUST exit non-zero and print the existing
  not-built message on stderr, distinguishable from other failures by that exact text.
- **FR-013**: The CLI's "another sync is running" message MUST be pinned by a test, because the menu-bar
  app depends on it.

**Menu-bar app**

- **FR-020**: The app MUST run on macOS as a menu-bar icon only, with no Dock icon and no window.
- **FR-021**: The app MUST obtain every fact and perform every action only by running the wame binary
  with `status --json`, `sync`, `sync --full`, `doctor` or `config --path`. It MUST NOT link the CLI
  package.
- **FR-022**: The app MUST locate wame by an explicit override (`WAME_BIN`), then next to its own
  executable, then on PATH.
- **FR-023**: The menu MUST contain, in order: a read-only status line that always shows the latest
  index status; a read-only outcome line that shows the last action's outcome until the next action
  starts, followed by the doctor failure lines when present; "Sync now"; "Full resync"; "Run doctor";
  "Open data folder"; "Quit". The outcome line is hidden or blank before the first action.
- **FR-024**: The status line MUST show the age from the index age wame reports, as "just now", "N min",
  "N h" or "N d" ago, with chat and message counts written with thousands separators (1,200).
- **FR-025**: The status MUST refresh every 60 seconds and after every finished action, without moving
  the next scheduled refresh because of unrelated menu activity. Scheduled refreshes are skipped while
  an action runs; one refresh runs when it finishes.
- **FR-026**: Actions MUST run in the background, one at a time. While one runs, the menu MUST stay
  responsive and the sync and doctor actions MUST be disabled.
- **FR-027**: The app MUST map outcomes, shown on the outcome line (the not-found and not-built states
  also show on the status line), to states: success; "Sync already running" (wame reports another
  sync); "Index not built" (the not-built message); "wame not found"; any other failure as the first
  line of wame's error output.
- **FR-028**: Doctor output MUST be summarised (all ok, or the number of failures) and each failed check
  shown with its detail. A failed readable check MUST show advice naming the app that launched
  wame-tray. When that check fails, wame itself opens the Full Disk Access settings pane, as it does
  from a terminal; the tray does not suppress this.
- **FR-029**: "Open data folder" MUST open the folder that contains the path `wame config --path`
  reports.
- **FR-030**: "Quit" MUST exit the app without stopping a running sync.
- **FR-031**: The app MUST open no network connections and MUST write no files of its own
  (constitution Principles II and V).
- **FR-033**: The app MUST NOT start a sync on its own (at launch, on a timer, or when the index is
  stale). Automatic syncing stays with the background launch agent.
- **FR-032**: The menu-bar icon MUST be a template image that adapts to light and dark menu bars, and
  MUST keep its position between launches.

**Documentation**

- **FR-040**: The README MUST explain how to build and start the app from a shell, the `WAME_BIN`
  override, and that macOS attributes Full Disk Access to whatever launched the app.
- **FR-041**: The CLI contract document MUST describe `wame status [--json]`, its output and its exit
  behaviour.

### Key Entities

- **Index status**: last sync time, index age in seconds, newest and oldest message times, chat count,
  message count, warnings. Produced by wame, and read by the app.
- **Tray state**: idle with status, job running (which job), the last job's outcome, wame not found.
  Lives only in the app's memory.
- **Doctor result**: one entry per check (database, readable, layout, index), each ok or failed with a
  detail.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: The owner can tell whether the index is current in one click, under 2 seconds after
  opening the menu.
- **SC-002**: Starting a sync from the menu takes one click, and the menu answers further clicks within
  a fraction of a second while it runs.
- **SC-003**: Every documented CLI command and every existing test behaves as before the
  reorganization; the gate passes with zero failures.
- **SC-004**: The CLI build pulls in zero GUI dependencies and keeps its minimum Rust version.
- **SC-005**: Each of the five outcome states in FR-027 is covered by an automated test.

## Assumptions

- macOS only: Windows and Linux stay out of scope, an owner decision (2026-11-28).
- v1 is started from a shell. An app bundle, login item, and syncing through the existing background
  agent (`launchctl kickstart`) are follow-ups (escalation E1).
- Whether the app and its Full Disk Access survive closing the launching terminal is checked by hand by
  the owner before the README promises it; until then the README says to keep the terminal open or
  use `nohup`.
- The visual check of the menu bar is a manual acceptance step for the owner. Automated tests cover
  the app's logic through a fake wame binary.
- Owner decisions and escalations E1–E4 (Fable, on the owner's behalf) in `specs/input/wame-tray.md` are
  binding inputs; the escalation log lives in `escalations.md` in this feature directory.
