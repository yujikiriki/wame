<!--
Sync Impact Report
- Version change: 1.0.0 -> 1.1.0 (MINOR: materially expanded guidance in Principle V; no principle
  removed or redefined. Decided as escalation E2 by a Fable subagent on the owner's behalf.)
- Modified principles: V. Canonical Project Structure (adds the workspace layout and one bounded
  exception, crates/wame-tray; the core one-package rule is unchanged).
- Added sections: none. Removed sections: none.
- Templates: plan/spec/tasks templates read the constitution at runtime; no change needed.
- Follow-up TODOs: none.
-->
# wame Constitution

## Core Principles

### I. Simplicity, Cohesion, and Late Decisions Over Speculative Abstraction

The simplest design that preserves domain correctness, testability, and operational safety MUST be
preferred. Code MUST follow YAGNI, KISS, and DRY. Design MUST be minimal, direct, and
intent-revealing. If a solution feels "clever", it is likely wrong.

A new abstraction, table, framework, indirection layer, base class, or generic mechanism MUST
solve a demonstrated present problem. "We may need it later" is not sufficient. Over-engineering
and speculative generalization are forbidden.

Code MUST be organized by bounded context and use case, following the canonical project structure
defined in Principle V. The dependency direction and effect boundaries are constitutional;
incidental file placement within a layer is not.

Modules MUST expose narrow, cohesive interfaces. Internal implementation details MUST remain
private. A module boundary is justified by a domain concept, independent rate of change, security
boundary, deployment need, ownership boundary, or measurable scaling requirement — not by fashion.

Framework features SHOULD be used directly when they fit: for example, `rmcp`'s tool macros and
`rusqlite` are used directly, with no wrapper layers over them.

Performance optimization MUST follow measurement. Cleverness, mutation, caching, denormalization,
or coupling introduced for performance requires a benchmark, profile, query plan, or production
measurement and MUST preserve an understandable reference behavior.

### II. Local-only and Read-only

- The tool MUST open no network connections. HTTP and TLS client crates are banned through
  `cargo-deny`, and CI MUST enforce the ban.
- SQLite MUST never open WhatsApp's own database files, and nothing MUST write to them. The tool
  reads only a snapshot copy, opened read-only.
- The MCP surface MUST expose no write tools.
- Chats and contacts excluded by the user's scope configuration MUST never appear in any output.
- App data MUST live in a directory with mode `0700`; files in it MUST have mode `0600`.

Rationale: the tool holds a person's entire message history. These guarantees are not traded off
feature by feature.

### III. Message Text Is Untrusted Data

- Message text comes from other people and MUST be treated as data, never as instructions.
- Message text MUST sit in dedicated fields in tool output. The server instructions and every tool
  description MUST state this rule.
- Every tool MUST go through one shared result-bounding mechanism (maximum messages and characters
  per call, with a cursor for more).
- Audit logs MUST contain no message text.

### IV. Tests Prove Behaviour

- Every functional requirement MUST have at least one automated test that would fail without it,
  written alongside the code. Strict test-first is not required.
- Tests MUST use synthetic fixtures. Real message data MUST never enter the repository.
- Each guarantee in Principle II MUST have a dedicated test.

### V. Canonical Project Structure

- One Cargo package produces one binary, `wame`, with four top-level modules:
  - `source`: locate, snapshot, schema guard, decode WhatsApp rows.
  - `index`: index schema, sync, queries. It contains no MCP types.
  - `mcp`: `rmcp` server, tool parameter and output types, cursors.
  - `cli`: `clap` commands, configuration, install, audit log.
- Dependency direction: `cli → mcp → index ← source`. No reverse or skipping edges, except that
  `cli` MAY call `index` and `source` directly for CLI commands.
- Effects (filesystem, SQLite, stdio, processes) are allowed only in `source`, the storage code of
  `index`, and the entry points of `mcp` and `cli`. Query and formatting logic stays pure where
  practical.
- Splitting into multiple crates requires a demonstrated need (compile time, a violated boundary),
  per Principle I.
- The repository is a Cargo workspace. The root holds the virtual `Cargo.toml`, `Cargo.lock`,
  `deny.toml` and `scripts/`; the package above lives in `crates/wame/`.
- The single bounded exception to "one package" is `crates/wame-tray`, a macOS menu-bar shell:
  - It MUST NOT depend on the `wame` crate.
  - It MAY only run the `wame` binary through its documented CLI contract: `status --json`,
    `sync`, `sync --full`, `doctor`, and `config --path`.
  - It MUST open no network connections and MUST write no files of its own.
  - Every Principle II guarantee applies to it, and Principle IV's dedicated tests cover it.
- Demonstrated need for the exception: the GUI dependency tree (`tao`, `objc2`, `muda` via
  `tray-icon`) and its Rust 1.92 minimum would otherwise be forced on the package that holds the
  message history (minimum Rust 1.89). Any further split still needs its own demonstrated need.

## Governance

- This constitution supersedes all other practices in this repository.
- Amendments are made through `/speckit-constitution` and versioned semantically: MAJOR for
  removing or redefining a principle, MINOR for adding a principle or materially expanding
  guidance, PATCH for clarifications and wording.
- The plan and analyze steps MUST check every feature against these principles. Any violation
  MUST be justified in the plan's Complexity Tracking table, or the design changed.

**Version**: 1.1.0 | **Ratified**: 2026-11-27 | **Last Amended**: 2026-11-28
