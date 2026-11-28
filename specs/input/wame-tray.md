# wame-tray: macOS menu-bar app + Cargo workspace

## Context
The owner wants a native tray (menu-bar) app that triggers the `wame` CLI, built with `tray-icon`, living in this repo,
which therefore becomes a Cargo workspace (monorepo). Owner decisions (2026-11-28): **macOS only** for now; **two crates**
(`crates/wame` = current package moved unchanged, `crates/wame-tray` = new). Implementation runs through the
`speckit-autopilot` skill (spec-kit specify → clarify → plan → tasks → analyze, then cursor-agent delegates on
`grok-4.7-high`). While the owner is away, every question goes to a Fable subagent and is logged below.

Key constraints found in exploration:
- Constitution (`.specify/memory/constitution.md`, Principle V) mandates one package; must be amended via `/speckit-constitution` first.
- `cli::sync::run` calls `std::process::exit` on failure codes 2/3/4 → the tray must run the CLI as a **subprocess**, never in-process.
- tray-icon 0.27 / tao 0.38 need Rust 1.92; the core stays on 1.89 → separate `rust-version` per crate (main argument for the split).
- There is no `status` subcommand; the tray needs one.

## Execution through speckit-autopilot
1. Do step 0 and step 1 (the constitution amendment) directly in this session, before autopilot starts (R1).
2. Feed this plan to `speckit-autopilot` as the feature description. Where autopilot would ask the owner a critical or
   high clarify question, or an analyze finding needs a decision, send it to a Fable subagent and append it to
   the escalation log (`specs/<feature>/escalations.md`). Findings still get fixed, never waived.
3. Autopilot delegates implementation to cursor-agent on `grok-4.7-high`, per the saved memory. Commits stay on
   delegate/epic branches; nothing is merged to master or pushed without the owner.

## Steps

### 0. Setup
- Branch `feat/wame-tray` off `master`; leave the unrelated `CLAUDE.md` deletion and `.beads/issues.jsonl` out of every commit.
- `bd` epic "wame-tray" with one child per step below.

### 1. Constitution amendment (`/speckit-constitution`)
Principle V → a workspace of exactly two packages: `wame` (four modules, single binary `wame`, unchanged rules) and
`wame-tray` (macOS menu-bar shell; MUST NOT depend on the `wame` crate; may use only the documented CLI contract
`status --json`, `sync [--full]`, `doctor`, `config --path`; opens no network connections, writes no files).
Demonstrated need: GUI deps (tao/objc2/muda) and the 1.92 toolchain would otherwise be forced on the CLI/MCP server.
Version bump: see escalation E2.

### 2. Workspace move (one commit, no behaviour change)
- `git mv src tests benches examples crates/wame/`; `git mv Cargo.toml crates/wame/Cargo.toml` with
  `version.workspace`, `edition.workspace`, `publish.workspace`, keep `rust-version = "1.89"`.
- Root virtual `Cargo.toml`: `members = ["crates/wame", "crates/wame-tray"]`, **`default-members = ["crates/wame"]`**
  (keeps `cargo run -- sync`, `cargo run --example make_fixture`, `cargo build --release` in README working),
  **`resolver = "3"`** (explicit — a virtual manifest has no edition), `[workspace.package] version = "0.1.0",
  edition = "2024", publish = false` (`publish = false` also fixes today's `cargo deny check licenses` "wame is unlicensed").
- `Cargo.lock`, `target/`, `deny.toml`, `scripts/` stay at root.
- `scripts/gate.sh`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `cargo deny check bans licenses`.
- Benches `benches/search.rs:399`, `benches/sync.rs:201`: scratch dir → `Path::new(env!("CARGO_TARGET_TMPDIR")).join("t045-scratch")`
  (otherwise lands in untracked `crates/wame/target/`); update `specs/001-whatsapp-mcp-server/measurements.md:30`.
- Verified safe: `#[path = "../tests/support/mod.rs"]` moves with its users; no `include_str!/include_bytes!`;
  insta snapshots resolve via `file!()`; `CARGO_PKG_VERSION` via inheritance; assert_cmd `cargo_bin("wame")` works in a workspace.
- Re-index codebase-memory / zvec-grep / Serena after the move.

### 3. `wame status [--json]` (core)
- `crates/wame/src/mcp/server.rs`: make `run_status` (~1604) public as `pub fn sync_status(path: &Path) -> Result<types::SyncStatus, String>`
  — same shape as MCP `get_sync_status` (contract says `--json` uses mcp-tools.md shapes) and same pinned messages
  (`NOT_BUILT`, `OLD_INDEX`, `READ_FAILED`). Documented difference: no server runtime warnings. (See E4.)
- New `crates/wame/src/cli/status.rs`: index-missing check as in `cli/query.rs:105-118` (zero-length index = not built),
  then `sync_status`. `--json` → one JSON line; human → `key: value` lines (`last sync: <ts> (12 min ago)`, `newest message:`,
  `oldest message:`, `chats:`, `messages:`, `warning:` ×n). Errors → `bail!` (exit 1, message on stderr), like `chats`/`search`.
- `crates/wame/src/cli/mod.rs`: `Command::Status { #[arg(long)] json: bool }`.
- Tests: new `crates/wame/tests/cli_status.rs` (reuse `synced`/`point_source`/`install_preferences`/`run` helpers from
  `cli_query.rs`): missing index → exit 1 + exact `NOT_BUILT`; after `sync --full` → exact JSON key set, counts match;
  human output. Add `status` to `tests/cli_help.rs` `COMMANDS` + `status --help` lists `--json`.
- Docs: `specs/001-whatsapp-mcp-server/contracts/cli.md`, README command list.

### 4. `crates/wame-tray` (bin `wame-tray`, edition 2024, `rust-version = "1.92"`)
- Deps: `tray-icon = { version = "0.27", default-features = false }`, `tao = { version = "0.38", default-features = false }`,
  `serde` (derive), `serde_json`, `anyhow`. Use `tray_icon::menu` re-export (no direct `muda`). Icon: see E3.
- Modules: `cli.rs` (locate binary, run it, parse status JSON / doctor lines / stderr mapping, age formatting — pure,
  unit-tested), `menu.rs` (items + state → text/enabled), `main.rs` (event loop).
- Event loop (tao 0.38, verified from source): `EventLoopBuilder::<UserEvent>::with_user_event().build()`;
  `tao::platform::macos::{EventLoopExtMacOS, ActivationPolicy}` → `set_activation_policy(ActivationPolicy::Accessory)` before `run`
  (no Dock icon); create tray at `Event::NewEvents(StartCause::Init)` with `TrayIconBuilder::with_icon_templated(icon)`
  (NOT deprecated `with_icon_as_template`), `Icon::from_rgba_with_scale(rgba, 36, 36, 2.0)`, `with_autosave_name("dev.wame.tray")`;
  keep `TrayIcon` in an `Option` in the closure. `MenuEvent::set_event_handler` forwards via proxy; `UserEvent` holds only
  `Send` data (ids, Strings). Refresh: `next_refresh: Instant`, `ControlFlow::WaitUntil`, refresh on `StartCause::ResumeTimeReached`
  (don't reset on every event); every 60 s and after each job.
- Menu: disabled status line ("Last sync 12 min ago · N chats · M messages" / "Index not built" / "Syncing…" /
  "wame not found — set WAME_BIN"), Sync now, Full resync, Run doctor (summary line; FAIL details as disabled items),
  Open data folder (parent of `wame config --path`, via `open`), Quit (does not kill a running sync).
- Jobs: one thread per job, `Command::output()`, `UserEvent::JobDone` back; sync/doctor items disabled while running.
  Mapping: stderr `another sync is running` → "Sync already running"; `NOT_BUILT` text → "Index not built"; other non-zero → first stderr line.
- Binary lookup: `WAME_BIN` → sibling of `current_exe()` → `PATH`.
- Age from `index_age_seconds` ("just now", "N min", "N h", "N d") — no time parsing.
- Doctor parsing: `^(database|readable|layout|index): (ok|FAIL)( .*)?$`.
- No cross-crate integration test (CARGO_BIN_EXE_wame isn't set for wame-tray); JSON shape is pinned in `cli_status.rs`,
  tray parser unit-tested on an inline sample.

### 5. `deny.toml`
`[graph] targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"]` (keeps GTK/Windows trees out); run
`cargo deny check bans licenses` and fix any real hit (expected clean: tao Apache-2.0, tray-icon/muda MIT/Apache, objc2 MIT, ICU Unicode-3.0).

### 6. Docs & close
README tray section (build `cargo build --release -p wame-tray`, `WAME_BIN`, FDA attribution — see E1); follow-up beads
per E1; close beads; record escalations with `bd remember`.

## Critical files
`Cargo.toml` (→ `crates/wame/Cargo.toml` + new root), `src/mcp/server.rs` (`run_status`), `src/cli/mod.rs`, new
`src/cli/status.rs`, `tests/cli_help.rs`, new `tests/cli_status.rs`, `benches/{search,sync}.rs`, `scripts/gate.sh`,
`deny.toml`, `.specify/memory/constitution.md`, `specs/001-whatsapp-mcp-server/contracts/cli.md`, `README.md`,
new `crates/wame-tray/{Cargo.toml,src/main.rs,src/cli.rs,src/menu.rs}`.

## Verification
1. `scripts/gate.sh` green (fmt, clippy workspace -D warnings, tests workspace, deny bans+licenses).
2. `cargo run -- status` and `cargo run -- status --json` against the real index; JSON matches MCP `get_sync_status` fields.
3. `cargo run -p wame-tray` from a terminal: icon appears in menu bar (no Dock icon), status line shows age/counts,
   Sync now → "Syncing…" then refreshed counts; run a second `wame sync` concurrently → "Sync already running";
   Run doctor → summary; Open data folder opens Finder; Quit exits.
4. `WAME_BIN=/nonexistent cargo run -p wame-tray` → "wame not found" state.
5. Headless-browser not applicable; manual menu-bar check is owner-run (log it as a bead if not done by an agent).

## Escalation log (Fable)
Owner away; questions go to a Fable subagent. Copied into `specs/<feature>/escalations.md` and `bd remember` once implementation starts.

| # | Question | Options | Decision | Reason |
|---|---|---|---|---|
| E1 | FDA attribution for tray-launched syncs | (a) terminal-launch v1 + follow-up beads for .app/login item; (b) minimal .app bundle in v1; (c) other | **(a)** | An unsigned bundle loses the grant on rebuild too, so (b) adds scope without fixing it; matches the README's model. Conditions: README says launch the binary from a shell (not `open`/Finder); the `launchctl kickstart` follow-up bead is the preferred next step. |
| E2 | Constitution bump | MINOR 1.1.0 / MAJOR 2.0.0 | **MINOR 1.1.0** | Uses Principle V's existing "demonstrated need" clause and adds constraints. Conditions: keep "one package, one binary, four modules" for the core and name the tray as the single bounded exception; extend Principle II guarantees to the tray; record the need. A general rewrite would be MAJOR. |
| E3 | Tray icon | (a) RGBA drawn in code; (b) PNG asset + `png 0.18` | **(a)** | Template icons use alpha only, so this is a small unit-testable pure function with no decode path or extra dependency. Fallback: `include_bytes!` raw RGBA, still no `png`. |
| E4 | Status JSON shape | reuse MCP `SyncStatus` via public `sync_status` / mirror struct | **Reuse** | `cli → mcp` is an allowed edge, and runtime warnings are server-process state. Conditions: insta snapshot test for `status --json`; specify the index-not-built case so the tray can tell it apart from a real failure. |

### Risks Fable raised, folded into the steps
- **R1 Sequencing:** amend the constitution (step 1) *before* speckit-autopilot's specify step, or analyze raises an unwaivable Principle V violation.
- **R2 Lock contention:** a busy lock exits 1 like other failures. Pin the stderr text `another sync is running` in a CLI test, which makes it part of the contract the tray matches on.
- **R3 doctor:** it opens System Settings itself, which is acceptable from the tray. Its "terminal app that launched wame" advice is wrong there, so the tray maps a `readable: FAIL` line to its own text ("grant Full Disk Access to the app that launched wame-tray").
- **R4 Binary lookup:** use `WAME_BIN`, then a sibling of `current_exe()`, then `PATH`, the same as `src/mcp/mod.rs:61`.
- **R5 MSRV drift:** diff `cargo tree -p wame` before and after adding the tray. Run `cargo +1.89 build -p wame` if that toolchain is installed; otherwise record it as an owner check.
- **R6 Licenses:** the gate runs `deny check bans licenses` (step 2).
- **R7 Tests (Principle IV):** keep the tao glue thin. Unit-test the menu model, the parsers and the icon function. Test the command runner against a **fake `wame` shell script** via `WAME_BIN` (states for ok, busy, not built and failure). The menu-bar check is a manual acceptance step for the owner.
- **R8 Event loop:** subprocesses run on worker threads, and the Dock icon is hidden with the activation policy (already in step 4).
- **R9 Bench scratch path:** already in step 2.
- **R10 Terminal lifetime:** check by hand whether the tray and its FDA grant survive closing the terminal before the README promises anything; otherwise document `nohup` or keeping the terminal open.
