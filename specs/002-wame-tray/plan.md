# Implementation Plan: wame-tray, a menu-bar companion for the wame CLI

**Branch**: `spec/wame-tray` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/002-wame-tray/spec.md`; approved plan
`specs/input/wame-tray.md`; escalation log [escalations.md](escalations.md).

## Summary

The repository becomes a Cargo workspace of two packages. `crates/wame` is the existing package,
moved unchanged apart from path fixes. `crates/wame-tray` is a new macOS menu-bar app built on
`tray-icon` and `tao`. The tray never links `wame`. It runs the `wame` binary as a subprocess, using a
new `wame status [--json]` command plus the existing `sync [--full]`, `doctor` and `config --path`.
`status --json` reuses the MCP `get_sync_status` type through a newly public
`mcp::server::sync_status`, so the two outputs cannot drift. The tray splits into a pure model (state,
parsing, formatting, icon pixels) with unit tests, a process runner tested against a fake `wame`
script, and a thin event-loop shell checked by hand. See [research.md](research.md).

## Technical Context

**Language/Version**: Rust, edition 2024. `crates/wame` stays at a minimum of 1.89. `crates/wame-tray`
needs 1.92, because tray-icon 0.27 and tao 0.38 declare it. The local toolchain is 1.95.

**Primary Dependencies**:
- `wame`: unchanged.
- `wame-tray`:
  - `tray-icon = { version = "0.27", default-features = false }` (menus come from its `tray_icon::menu`
    re-export of `muda`)
  - `tao = { version = "0.38", default-features = false }`
  - `serde` (derive), `serde_json`, `anyhow`
  - dev-dependencies: `tempfile`, and `toml` for the manifest test. Both are already in the lockfile.

These are the approved new dependencies (tray-icon was the owner's choice; the plan was approved on
2026-11-28). Anything beyond them needs approval.

**Storage**: none in the tray, which writes no files (FR-031). `wame status` reads the existing index
read-only.

**Testing**:
- `cargo test --workspace`.
- `wame`: assert_cmd integration tests, plus an `insta` JSON snapshot for `status --json`.
- `wame-tray`: unit tests for its model, and runner tests against fake `wame` shell scripts in
  `tempfile` directories, passed as an explicit binary path (not through the process environment).
- Menu-bar visuals are a manual check by the owner.

**Target Platform**: macOS on Apple Silicon. `deny.toml` evaluates `aarch64-apple-darwin` and
`x86_64-apple-darwin` only.

**Project Type**: a Cargo workspace with a CLI and MCP server package, and a desktop menu-bar app
package.

**Performance Goals**: the menu responds immediately while a job runs (SC-002). The status line is
fresh within 60 seconds.

**Constraints**:
- The tray opens no network connections, writes no files and doesn't link `wame` (constitution V).
- One job at a time.
- No timer reset on unrelated events.
- `default-members = ["crates/wame"]`, so `cargo run`, `cargo build --release` and examples keep
  their meaning.

**Scale/Scope**: one user and one menu. The tray is about 600–900 lines including tests.

No NEEDS CLARIFICATION items remain. They were resolved in the spec's Clarifications section and in
[research.md](research.md).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.* Constitution 1.1.0.

| Principle | Check | Result |
|---|---|---|
| I. Simplicity | Two packages, no more. No shared library crate, no `[workspace.lints]`, no `png` decoder (icon drawn in code, E3), no `regex` (doctor lines parsed with `split_once`), no IPC (plain subprocess calls). The core reuses `sync_status` rather than mirroring the struct (E4). The tray model is plain structs and functions. | PASS |
| II. Local-only, read-only | The tray adds no network crates. `cargo deny check bans` covers the workspace, and the gate adds `licenses`. The tray writes no files: a source-scan test, and children get null stdin with captured output (see data-model.md, "Guarantees"). `status` opens the index read-only through the existing `open_read_only`. Excluded chats can't appear: `status` prints only counts and timestamps, the same as the MCP tool. | PASS |
| III. Untrusted message text | No message text reaches the tray. `status` prints counts, timestamps and stored warnings, as the MCP tool does today. The `Job` enum excludes `chats` and `search`. | PASS |
| IV. Tests prove behaviour | Every FR maps to a test (see the table below). The tray's Principle II guarantees each have a dedicated test. Synthetic fixtures only. | PASS |
| V. Structure | Workspace root holds the virtual `Cargo.toml`, `Cargo.lock`, `deny.toml` and `scripts/`. `crates/wame` keeps its four modules and the edge `cli → mcp` (the status command calls `mcp::server::sync_status`). `crates/wame-tray` has no `wame` dependency, enforced by a manifest test, and uses only the five documented commands. | PASS |

Post-design re-check (after Phase 1): PASS, with no new violations. Complexity Tracking stays empty.

### FR → test map

| FR | Test |
|---|---|
| FR-001, FR-002, FR-003 | `crates/wame-tray/tests/workspace.rs`: parses the root and both package manifests and asserts the members, default-members, both `rust-version`s and that wame-tray has no `wame` dependency. Also the README commands in quickstart §1. |
| FR-004, FR-005 | `scripts/gate.sh` content and the deny run (quickstart §1). |
| FR-006 | Benches use `CARGO_TARGET_TMPDIR`. Checked by `git status` staying clean after `cargo bench -p wame --no-run` (quickstart §1). |
| FR-010, FR-011, FR-012 | `crates/wame/tests/cli_status.rs`: human output, a JSON snapshot whose keys match `get_sync_status`, the missing index, an empty index file and the old schema. |
| FR-013 | `crates/wame/tests/cli_sync.rs`: a new case that holds `index.lock` and asserts stderr contains `another sync is running`. |
| FR-020 | `model.rs` unit test pins `TrayConfig` (policy Accessory). `tests/guarantees.rs` asserts that main.rs takes the policy from `TrayConfig` and creates no window. Visual check in quickstart §4. |
| FR-021, FR-031 | Unit tests in `runner.rs` for the `Job` enum's argument lists. `tests/workspace.rs` checks that there is no `wame` dependency and no `deny.toml`-banned crate in `cargo metadata` for wame-tray. `tests/guarantees.rs` scans the source for file-writing calls. |
| FR-022 | `locate.rs` unit tests for override, then sibling, then PATH, and for not found. |
| FR-023, FR-024, FR-027, FR-028 | `model.rs` and `parse.rs` unit tests: the rendering of each state into menu lines, age and count formatting, and doctor parsing including the readable-check advice. |
| FR-025, FR-026, FR-033 | `model.rs` transition tests with injected `Instant`s: deadlines, skipping while busy, refresh after a job, items disabled while busy, and no auto-sync transition. |
| FR-029, FR-030 | `model.rs` test: `config --path` output maps to its parent dir (T019). `model.rs` test: Quit while busy yields Exit without a kill. |
| FR-032 | `icon.rs` tests (36×36×4 bytes, colour channels zero, non-empty alpha). `model.rs` test pins `TrayConfig` (templated, autosave `dev.wame.tray`, 36 px at scale 2.0). `tests/guarantees.rs` asserts that main.rs passes them from `TrayConfig`. |
| FR-040, FR-041 | Doc review against quickstart. |
| SC-005 | `tests/runner_fake.rs` against a fake `wame` for success, busy, not built, not found and other failure. |

## Project Structure

### Documentation (this feature)

```text
specs/002-wame-tray/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── escalations.md
├── contracts/
│   ├── cli-status.md        # wame status [--json]
│   └── tray-cli.md          # the commands the tray may run and how it reads them
└── tasks.md                 # /speckit-tasks
```

### Source Code (repository root)

```text
Cargo.toml                   # virtual workspace: members, default-members, resolver 3, [workspace.package]
Cargo.lock
deny.toml                    # + [graph] targets (macOS only)
scripts/gate.sh              # fmt --all, clippy --workspace, test --workspace, deny bans licenses
crates/
├── wame/                    # moved: src/ tests/ benches/ examples/ Cargo.toml
│   ├── src/cli/status.rs    # NEW: wame status [--json]
│   ├── src/cli/index_file.rs # NEW (T024): index-file checks shared by status and query
│   ├── src/cli/mod.rs       # + Command::Status
│   ├── src/mcp/server.rs    # run_status → pub fn sync_status
│   ├── tests/cli_status.rs  # NEW
│   ├── tests/cli_sync.rs    # + busy-lock message case
│   ├── tests/cli_help.rs    # + status
│   └── benches/{search,sync}.rs  # scratch → CARGO_TARGET_TMPDIR
└── wame-tray/               # NEW
    ├── Cargo.toml           # rust-version 1.92, version/edition/publish inherited
    ├── src/main.rs          # tao event loop + tray-icon glue only
    ├── src/model.rs         # TrayState, TrayConfig, transitions, render (pure)
    ├── src/parse.rs         # status JSON, doctor lines, stderr mapping, age/count formatting (pure)
    ├── src/locate.rs        # WAME_BIN → sibling → PATH (pure over inputs)
    ├── src/runner.rs        # Job enum → std::process::Command, Outcome
    ├── src/icon.rs          # 36×36 RGBA template glyph (pure)
    └── tests/{workspace.rs,guarantees.rs,runner_fake.rs}
```

The tray is a binary-only package. To let its `tests/` reach the modules, it has a small `src/lib.rs`
that declares the pure modules, and `main.rs` uses them. This is the standard Cargo layout, not an
extra crate.

**Structure Decision**: the two-crate workspace above, per the owner's decision (2026-11-28) and
constitution 1.1.0, Principle V. The tray's modules follow its use cases (locate, run, parse, model,
render). Only `main.rs` touches tao and tray-icon, which keeps the untestable part thin (R7).

## Complexity Tracking

None. The second package is permitted explicitly by constitution 1.1.0, Principle V.
