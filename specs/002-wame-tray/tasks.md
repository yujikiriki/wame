---

description: "Task list for wame-tray, a menu-bar companion for the wame CLI"
---

# Tasks: wame-tray, a menu-bar companion for the wame CLI

**Input**: Design documents from `specs/002-wame-tray/`

**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/ (cli-status.md,
tray-cli.md), quickstart.md, escalations.md

**Tests**: Required (constitution IV). Every implementation task writes the tests for the
requirements it implements, in the files it names. A task is done only when those tests pass and the
gate passes. Before T004 the gate is `cargo fmt --all --check && cargo clippy --workspace
--all-targets -- -D warnings && cargo test --workspace && cargo deny check bans`; from T004 on it is
`scripts/gate.sh`. Synthetic fixtures and fake `wame` scripts only.

**Owner-run**: tasks marked **(owner-run)** need the owner's real WhatsApp data, the real menu bar or
another toolchain. No automated agent runs them.

**Claude-run**: tasks marked **(claude-run)** need git history operations (`git mv`) or bead
creation, which delegates may not do.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel: different files, no dependencies on incomplete tasks.
- **[Story]**: Which user story the task belongs to (US1–US6 in spec.md).

## Path Conventions

This is a Cargo workspace. The existing package is under `crates/wame/` (its `src/`, `tests/`,
`benches/` and `examples/`), and the new package under `crates/wame-tray/`. The root holds
`Cargo.toml`, `Cargo.lock`, `deny.toml` and `scripts/`. Paths below are relative to the repository
root.

---

## Phase 1: Setup (Workspace, US6 foundation)

**Purpose**: turn the repository into the two-package workspace without changing behaviour
(US6, FR-001 to FR-006).

- [X] T001 (claude-run) Record the baseline dependency tree before the move: `cargo tree -e normal --prefix none | sort -u > specs/002-wame-tray/baseline-tree.txt`. It is used by T005 (R5).
- [X] T002 (claude-run) Move the package. Run `git mv src tests benches examples crates/wame/` and `git mv Cargo.toml crates/wame/Cargo.toml`. In `crates/wame/Cargo.toml`, use `version.workspace = true`, `edition.workspace = true` and `publish.workspace = true`, and keep `rust-version = "1.89"`. Write a new virtual root `Cargo.toml`: `[workspace] members = ["crates/wame"]`, `default-members = ["crates/wame"]`, `resolver = "3"`, `[workspace.package] version = "0.1.0", edition = "2024", publish = false` (research.md T9). Then `cargo test --workspace` must pass unchanged.
- [X] T003 [P] Fix the bench scratch path: in `crates/wame/benches/search.rs` (~line 399) and `crates/wame/benches/sync.rs` (~line 201), replace `env!("CARGO_MANIFEST_DIR")/target/t045-scratch` with `Path::new(env!("CARGO_TARGET_TMPDIR")).join("t045-scratch")`, and update `specs/001-whatsapp-mcp-server/measurements.md` (~line 30). Acceptance: `cargo bench -p wame --no-run` succeeds and `git status --short` stays clean afterwards (FR-006).
- [X] T004 [P] Gate and deny. In `scripts/gate.sh`, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `cargo deny check bans licenses`. In `deny.toml`, add `targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"]` under `[graph]`. Acceptance: `scripts/gate.sh` exits 0. This includes the licenses check, which needs `publish = false` from T002 (FR-004, FR-005).

---

## Phase 2: Foundational (the tray package exists)

**Purpose**: the `wame-tray` package skeleton, its dependencies and its structural guarantees. Every
tray story depends on it.

- [X] T005 Create `crates/wame-tray/Cargo.toml`: package `wame-tray`, `rust-version = "1.92"`, version, edition and publish inherited, dependencies `tray-icon = { version = "0.27", default-features = false }`, `tao = { version = "0.38", default-features = false }`, `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"` and `anyhow = "1"`, dev-dependencies `tempfile = "3"` and `toml = "1"`. Add `crates/wame-tray/src/lib.rs`, declaring the empty modules `locate`, `parse`, `runner`, `model` and `icon`, and `crates/wame-tray/src/main.rs` with a `fn main() {}` placeholder. Add `"crates/wame-tray"` to `members` in the root `Cargo.toml`, leaving `default-members` unchanged. Acceptance: `cargo build -p wame-tray` succeeds, and `cargo tree -p wame -e normal --prefix none | sort -u` equals `specs/002-wame-tray/baseline-tree.txt` apart from the `wame` path line (R5, FR-003).
- [X] T006 Write the workspace and dependency guarantees test in `crates/wame-tray/tests/workspace.rs`. It parses the root and both package manifests with `toml` and asserts:
  - members are exactly `crates/wame` and `crates/wame-tray`;
  - `default-members == ["crates/wame"]`;
  - `rust-version` is `1.89` for wame and `1.92` for wame-tray;
  - wame-tray has no dependency named `wame` in any table.

  It also runs `cargo metadata --format-version 1 --filter-platform aarch64-apple-darwin` through `env!("CARGO")` and asserts that no package in wame-tray's resolved dependency closure is in `deny.toml`'s `[bans] deny` list (FR-001, FR-002, FR-003, FR-021, FR-031 "no network").

**Checkpoint**: the workspace builds, the gate is green, and the tray package compiles empty.

---

## Phase 3: User Story 2 - Check status from the terminal (Priority: P1)

**Goal**: `wame status [--json]` per `contracts/cli-status.md`.

**Independent Test**: `cargo test -p wame --test cli_status --test cli_sync --test cli_help`, plus
quickstart §2.

- [X] T007 [US2] Implement `wame status [--json]`:
  - In `crates/wame/src/mcp/server.rs`, rename `run_status` to `pub fn sync_status(path: &Path) -> Result<types::SyncStatus, String>` and update its caller. Behaviour is unchanged.
  - Add `crates/wame/src/cli/status.rs`. It uses the index-missing and zero-length check from `crates/wame/src/cli/query.rs` (~lines 105-118), then calls `sync_status`. It prints the human lines or one JSON line per `contracts/cli-status.md`, and turns errors into `bail!(msg)`.
  - Add `Command::Status { #[arg(long)] json: bool }` and its dispatch in `crates/wame/src/cli/mod.rs`.
  - Tests:
    - New `crates/wame/tests/cli_status.rs`, reusing the helpers that `crates/wame/tests/cli_query.rs` uses. Cover: a missing index and a zero-length `index.db` (exit 1, exact `NOT_BUILT` text); the human output after `sync --full` (every line, counts matching the fixture, ages bucketed); an `insta` JSON snapshot of `status --json` with the volatile values redacted, whose key set equals the keys of `serde_json::to_value(types::SyncStatus { .. })` built in the test (the same type the MCP tool returns); an old schema version (exact `OLD_INDEX` text).
    - In `crates/wame/tests/cli_help.rs`, add `status` to `COMMANDS` and assert that `status --help` lists `--json` (FR-010, FR-011, FR-012).
- [X] T008 [P] [US2] Pin the busy message: in `crates/wame/tests/cli_sync.rs`, add a test that creates the app dir with `wame::cli::paths::create_app_dir_in`, opens `index.lock` there and holds it with `File::try_lock` in the test process, runs `wame sync`, and asserts a non-zero exit and that stderr contains `another sync is running` (FR-013).
- [X] T009 [P] [US2] Document the command: add a `status` section and the usage line to `specs/001-whatsapp-mcp-server/contracts/cli.md`, matching `specs/002-wame-tray/contracts/cli-status.md` (FR-041).

**Checkpoint**: `wame status --json` is the tray's contract and is pinned by tests.

---

## Phase 4: User Story 1 - See index freshness at a glance (Priority: P1) 🎯 MVP

**Goal**: the tray launches, finds wame, and shows a live status line (FR-020 to FR-025, FR-031,
FR-032).

**Independent Test**: `cargo test -p wame-tray`, plus quickstart §4 steps 1, 2 and 8 (owner).

- [X] T010 [P] [US1] Implement `crates/wame-tray/src/locate.rs`: a pure `locate(override_bin: Option<&OsStr>, exe: &Path, path_var: Option<&OsStr>, exists: impl Fn(&Path) -> bool) -> Option<PathBuf>`, in the order `WAME_BIN`, then the sibling `wame` of `exe`, then the first `wame` on `PATH` (research.md T6). Unit tests: each source wins over the later ones, a non-existent override falls through, an empty PATH works, and nothing found gives `None` (FR-022).
- [X] T011 [P] [US1] Implement `crates/wame-tray/src/parse.rs`, all pure:
  - `parse_status(stdout) -> Result<StatusSnapshot, ()>` for data-model.md `StatusSnapshot.index_age_seconds`, `.chats`, `.messages`, `.warnings`. Unknown fields are ignored.
  - `classify(exit_ok, stderr) -> Option<Failure>`, mapping to data-model.md `Outcome` Busy, NotBuilt and Failed (first non-empty stderr line, `error: ` stripped, at most 80 characters) per `contracts/tray-cli.md`.
  - `format_age(secs)`: just now, N min, N h, N d ago.
  - `format_count(n)`, with thousands separators.
  - `parse_doctor(stdout) -> Vec<Check>` for data-model.md `DoctorReport` (`Check.name`, `.ok`, `.detail`), using `split_once`, with no regex. The readable FAIL detail is replaced by the advice in research.md T8.
  - Unit tests for every branch, including the bucket boundaries 59/60/3599/3600/86399/86400, 0 and 1,234,567, unparseable JSON, and unknown doctor lines (FR-024, FR-027, FR-028).
- [X] T012 [P] [US1] Implement `crates/wame-tray/src/icon.rs`: a pure `glyph() -> Vec<u8>` giving a 36×36 RGBA template image (a speech bubble or "w" mark, black, with alpha coverage) (research.md T5). Unit tests: the length is 36·36·4, every RGB byte is 0, and the alpha covers more than 10% and less than 90% of the pixels (FR-032).
- [X] T013 [US1] Implement `crates/wame-tray/src/runner.rs`:
  - The `Job` enum from data-model.md (`Status`, `Sync`, `FullSync`, `Doctor`, `ConfigPath`), with `fn args(&self) -> &'static [&'static str]`.
  - `run(bin: &Path, job: Job) -> Outcome`. It spawns with `stdin(Stdio::null())`, captures stdout and stderr, maps a spawn `NotFound` to `Outcome::NotFound`, and otherwise uses `parse::classify`.
  - Tests:
    - Unit tests for each job's argv, exactly as listed in `contracts/tray-cli.md`, and that the set of all `Job::args` equals exactly those five argvs (the no-message-text guarantee: no `chats` or `search`).
    - New `crates/wame-tray/tests/runner_fake.rs`, which writes fake `wame` shell scripts into a `tempfile` dir. Cover: status JSON ok; busy (stderr `error: another sync is running`, exit 1); not built; generic failure with multi-line stderr; exit 0 with garbage output for Status (giving Unexpected); a missing binary (NotFound); and a fake that records its argv to a file inside the temp dir, to prove the exact arguments (SC-005, FR-021, FR-027).
  - Depends on T011.
- [X] T014 [US1] Implement `crates/wame-tray/src/model.rs`:
  - data-model.md `TrayState` (`binary`, `status`, `running`, `outcome`, `doctor`, `next_refresh`), with only these transitions from the data-model.md table, as pure methods that take `now: Instant` and return the jobs to start: Start, refresh tick, Status done and Quit. The Sync, Doctor and ConfigPath transitions belong to T017–T019.
  - `render(&TrayState) -> Vec<Line>` per data-model.md "Menu rendering". Every line appears, and until T017–T019 land the action items render disabled.
  - data-model.md `TrayConfig`, with its values pinned by unit tests (E1).
  - The transition methods return jobs and never run them, so no job can run on the event-loop thread (SC-001, SC-002 proxy; the owner confirms the timing in T022).

  Unit tests:
  - Start with and without a binary.
  - A refresh tick when idle starts Status; when busy it skips and reschedules.
  - A refresh deadline isn't moved by unrelated events.
  - Status done leaves `outcome` untouched.
  - The rendered lines for every `StatusLine` variant.
  - With no binary, every action is disabled; Quit is always enabled.
  - No transition ever starts Sync or FullSync without a user action.
  - `TrayConfig::default()` has policy Accessory, autosave `dev.wame.tray`, templated `true`, size 36 and scale 2.0 (FR-020, FR-023, FR-024, FR-025, FR-026, FR-032, FR-033).

  Depends on T011 and T013.
- [X] T015 [US1] Implement `crates/wame-tray/src/main.rs` as glue only (research.md T4):
  - Build `EventLoopBuilder::<UserEvent>::with_user_event()` and set the activation policy from `TrayConfig`.
  - At `StartCause::Init`, build the tray with `with_icon_templated`, `with_autosave_name` and `Icon::from_rgba_with_scale`, taking every value from `model::TrayConfig` (no literals), and the menu from `model::render`.
  - Create no window.
  - Forward `MenuEvent`s through the proxy. `UserEvent` holds `Send` data only.
  - Run jobs on `std::thread::spawn`, which sends `UserEvent::JobDone(job, outcome)`.
  - Use `ControlFlow::WaitUntil(state.next_refresh)`.
  - Update the menu items in place (`set_text`, `set_enabled`) after every state change.
  - Quit exits without killing children.
  - `cargo clippy -p wame-tray --all-targets -- -D warnings` must be clean, with no deprecated tray-icon APIs.
  - Wire Status refresh and Quit only. The Sync, FullSync, Doctor and Open data folder items render disabled until T017–T019 wire them.

  Depends on T010–T014.
- [X] T016 [US1] Write the Principle II guarantee tests in `crates/wame-tray/tests/guarantees.rs`. They read every `.rs` file under `crates/wame-tray/src/` and assert that there are no occurrences of `fs::write`, `File::create`, `OpenOptions`, `create_dir`, `fs::rename` or `std::net` (FR-031, data-model.md "Guarantees"). For `main.rs` they also assert (E1, FR-020, FR-032):
  - `set_activation_policy`, `with_icon_templated` and `with_autosave_name` each appear, and each call's argument references `TrayConfig` or a binding taken from it, not a literal;
  - `main.rs` contains no `WindowBuilder` and no `Window::new`.

  Depends on T015.

**Checkpoint**: MVP. The tray shows a live status line.

---

## Phase 5: User Story 3 - Sync from the menu (Priority: P2)

**Goal**: "Sync now" and "Full resync", with outcomes on the outcome line (FR-026, FR-027; clarify
Q2).

**Independent Test**: `cargo test -p wame-tray model::` plus `--test runner_fake`.

- [X] T017 [US3] Extend `crates/wame-tray/src/model.rs` and its tests for the user Sync and FullSync transitions:
  - The outcome becomes "Syncing…" and the items are disabled.
  - On job done, the outcome becomes "Sync finished", "Sync already running", "Index not built" or the failure line, followed by an immediate Status refresh.
  - A failure line persists across later refresh ticks until the next user action.
  - Sync and doctor items stay disabled while a job runs.

  In `crates/wame-tray/src/main.rs`, enable and wire the "Sync now" and "Full resync" items to run `Job::Sync` / `Job::FullSync` on a worker thread. Depends on T015 (runs in parallel with T016, owner decision 2026-11-28; the epic gate runs T016's guarantee tests after both merge).

---

## Phase 6: User Story 4 - Check health from the menu (Priority: P3)

**Goal**: "Run doctor", with a summary and FAIL lines (FR-028; clarify Q1).

**Independent Test**: `cargo test -p wame-tray`.

- [X] T018 [US4] Extend `crates/wame-tray/src/model.rs` for the Doctor transitions and rendering:
  - "Running doctor…".
  - The summary: "Doctor: all checks ok" or "Doctor: N check(s) failed".
  - A `✗ <name>: <detail>` line per failure, using data-model.md `Check.name` and `Check.detail`.
  - Doctor lines are cleared when a new action starts.
  - The readable advice comes from `parse_doctor`.
  - Add a `runner_fake.rs` case where the fake doctor exits 1 with one FAIL line.
  - In `crates/wame-tray/src/main.rs`, enable and wire "Run doctor".

  Depends on T017.

---

## Phase 7: User Story 5 - Convenience actions (Priority: P3)

**Goal**: "Open data folder" and "Quit" (FR-029, FR-030).

- [X] T019 [US5] In `crates/wame-tray/src/model.rs`, map an Ok `ConfigPath` outcome to the parent directory (a pure function, unit-tested with absolute paths, a trailing newline and an empty output). In `crates/wame-tray/src/main.rs`, run `/usr/bin/open <dir>` on a worker thread. Add a model test that Quit while busy yields Exit and records no kill. Depends on T018.

---

## Phase 8: Polish & Cross-Cutting

- [X] T020 [P] Update `README.md`:
  - Add `status` to the command list.
  - Add a "Menu-bar app" section covering:
    - building with `cargo build --release -p wame -p wame-tray`;
    - starting `./target/release/wame-tray` from a shell that has Full Disk Access, with the `nohup` variant;
    - the `WAME_BIN` override;
    - that macOS attributes Full Disk Access to whatever launched the tray;
    - that it is macOS-only and never syncs on its own.
  - Keep the existing commands unchanged (FR-040, E1, R10).

  Depends on T007 and T015.
- [X] T021 Run quickstart §1–§3 (`specs/002-wame-tray/quickstart.md`) on the epic branch and fix whatever fails. Depends on T001–T020.
- [X] T022 (owner-run) Quickstart §4: the manual menu-bar check, steps 1–9 including R10, and `cargo +1.89 build -p wame` if that toolchain is available. Record the R10 result in `README.md`.
- [X] T023 (claude-run) File follow-up beads under the feature epic: an `.app` bundle with `LSUIElement` and a stable FDA grant; a login item; "Sync now" through `launchctl kickstart gui/$UID/dev.wame.sync` when the agent is installed (E1, preferred); and re-indexing the code-search tools after the move.

---

## Dependencies & Execution Order

- **Setup (T001 → T002 → {T003, T004})**: T001 must run before the move. T003 and T004 touch
  disjoint files.
- **Foundational (T005 → T006)**: needs T002. T004's gate applies from here on.
- **US2 (T007, T008, T009)**: need T002. The three tasks touch disjoint files (`server.rs`, `status.rs`,
  `mod.rs`, `cli_status.rs` and `cli_help.rs` / `cli_sync.rs` / `specs/001/.../cli.md`), so they run in
  parallel. US2 doesn't need the tray package.
- **US1 (T010, T011, T012 in parallel → T013 → T014 → T015 → T016)**: needs T005. T013 and T014 use
  the `parse` types. The tray's behaviour relies on US2's contract, but its tests use fake scripts, so
  US1 can run alongside US2.
- **US3 → US4 → US5 (T017 → T018 → T019)**: these run in sequence, because all three edit `model.rs`.
- **Polish**: T020 after T007 and T015. T021 after everything. T022 is the owner's. T023 is Claude's,
  at any time after the epic exists.

### File map (dispatch-time disjointness)

| Task | Files |
|---|---|
| T003 | `crates/wame/benches/{search,sync}.rs`, `specs/001-whatsapp-mcp-server/measurements.md` |
| T004 | `scripts/gate.sh`, `deny.toml` |
| T005 | `Cargo.toml`, `Cargo.lock`, `crates/wame-tray/{Cargo.toml,src/lib.rs,src/main.rs}` |
| T006 | `crates/wame-tray/tests/workspace.rs` |
| T007 | `crates/wame/src/mcp/server.rs`, `crates/wame/src/cli/{status.rs,mod.rs}`, `crates/wame/tests/{cli_status.rs,cli_help.rs}`, `crates/wame/tests/snapshots/cli_status__*.snap` |
| T008 | `crates/wame/tests/cli_sync.rs` |
| T009 | `specs/001-whatsapp-mcp-server/contracts/cli.md` |
| T010 | `crates/wame-tray/src/locate.rs` |
| T011 | `crates/wame-tray/src/parse.rs` |
| T012 | `crates/wame-tray/src/icon.rs` |
| T013 | `crates/wame-tray/src/runner.rs`, `crates/wame-tray/tests/runner_fake.rs` |
| T014 | `crates/wame-tray/src/model.rs` |
| T015 | `crates/wame-tray/src/main.rs` |
| T016 | `crates/wame-tray/tests/guarantees.rs` |
| T017–T019 | `crates/wame-tray/src/model.rs`, `crates/wame-tray/src/main.rs` (+ `tests/runner_fake.rs` in T018) |
| T020 | `README.md` |

Shared-file note: T005 declares the file modules in `lib.rs` (`pub mod icon; locate; model; parse;
runner;`) and creates each module file with only a doc comment. T010–T014 fill their own file and
never edit `lib.rs`. This was corrected during T005: inline `pub mod x {}` declarations could not be
filled without editing `lib.rs`.

## Parallel Example

```text
After T005:  T006 | T010 | T011 | T012        (disjoint files)
After T002:  T003 | T004 | T007 | T008 | T009 (disjoint files; run up to 3 at once)
```

## Implementation Strategy

1. Setup and Foundational, then US2 (the contract), then US1 (MVP: a tray with a live status line).
2. Then US3, US4 and US5 on the model, in order.
3. Polish: the README, then the quickstart run, then the owner check.

### Story → FR coverage

US6 → T001–T006, T021; US2 → T007–T009; US1 → T010–T016; US3 → T017; US4 → T018 (with T011);
US5 → T019; docs → T009, T020; owner checks → T022.

## Phase 9: Convergence

- [X] T024 CRITICAL: Remove the duplicated index helpers. `crates/wame/src/cli/status.rs` (`index_missing`, `unreadable`, `strip_paths`, and the `paths::index_path()` error mapping) copies `crates/wame/src/cli/query.rs` verbatim. Move them into one shared `pub(crate)` module (e.g. `crates/wame/src/cli/index_file.rs`) used by both, with no change to `chats`/`search` output; existing tests stay green per Constitution I (partial)
- [X] T025 In `crates/wame/src/cli/status.rs`, map a non-NotFound failure of `paths::index_path()` or the index metadata read to the `READ_FAILED` text ("The index could not be read. Run: wame sync") and add a test for it in `crates/wame/tests/cli_status.rs` per contracts/cli-status.md Errors (contradicts). Depends on T024.
- [X] T026 Remove the T014–T018 staging indirection from `crates/wame-tray/src/model.rs` (`Wired`, `WIRED`, `render_with`, now all-true): fold the enablement rule into `render`, point the tests at `render`, keep every test's assertion per Constitution I (unrequested)
