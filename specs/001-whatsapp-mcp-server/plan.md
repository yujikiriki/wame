# Implementation Plan: wa-mcp — WhatsApp history for Claude over MCP

**Branch**: `spec/wa-mcp-whatsapp-server` | **Date**: 2026-11-27 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/001-whatsapp-mcp-server/spec.md`

## Summary

A single Rust binary, `wa-mcp`, for macOS. `sync` snapshots WhatsApp Desktop's SQLite database
(never opening the original with SQLite), checks its layout, and writes a derived SQLite + FTS5
index under `~/Library/Application Support/wa-mcp/`. `serve` exposes that index read-only to Claude
as seven MCP tools over stdio, with every result bounded, message text marked untrusted, and each
call audited without message text. CLI commands cover health checks, terminal queries, install into
Claude Desktop / Claude Code, configuration and purge. Design follows input Part 2 except where the
constitution removes speculative parts (one package instead of four crates; no source trait,
connection pool, custom aggregate, rolling log file, base64 cursors or `excluded` column) — see
[research.md](research.md).

## Technical Context

**Language/Version**: Rust stable ≥ 1.89, edition 2024 (`std::fs::File::try_lock`).

**Primary Dependencies**: `rmcp` (`default-features = false`; `server`, `macros`, `transport-io`),
`tokio` (`rt`, `macros`), `rusqlite` (`bundled`), `clap` (derive), `serde`, `serde_json`, `toml`,
`time` (`local-offset`, `formatting`, `parsing`), `thiserror`, `anyhow`, `tracing`,
`tracing-subscriber`, `plist`, `comfy-table`, `sha2`. Schema derive through `rmcp::schemars`. Any
dependency beyond this list needs the user's approval.

**Storage**: SQLite index file with FTS5 (`unicode61 remove_diacritics 2`), WAL mode; source is a
read-only snapshot copy of WhatsApp's `ChatStorage.sqlite` (+ `-wal`, `-shm`).

**Testing**: `cargo test` with `proptest`, `insta` (json), `tempfile`, `assert_cmd`; `criterion`
benches; `cargo deny check bans`; a `sandbox-exec` no-network test. Synthetic fixture only.

**Target Platform**: macOS on Apple Silicon (v1); WhatsApp Desktop data locations per input §2.2.

**Project Type**: CLI tool + stdio MCP server in one binary.

**Performance Goals**: search p95 < 200 ms on 1M messages; full sync < 5 min; incremental after
1,000 new messages < 5 s (SC-001..003, developer's Apple Silicon Mac).

**Constraints**: no network, no HTTP code in the dependency tree; never opens or writes WhatsApp's
files with SQLite; stdout reserved for MCP frames in `serve`; ≤ 200 messages and ≤ 40,000 chars per
tool call; app dir `0700`, files `0600`.

**Scale/Scope**: one user, one account, up to ~1M messages and a few thousand chats.

No NEEDS CLARIFICATION items remain (resolved in spec Clarifications and research.md).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle | Check | Result |
|---|---|---|
| I. Simplicity, late decisions | One package; no trait between source and index (plain structs, R7); no connection pool (R4), no custom SQL aggregate (R3), no rolling log file (R15), no base64 cursor encoding (R12), no `excluded` column (R8), no `directories` crate (R17); performance work only after `criterion` numbers. Framework features used directly (`rmcp` macros incl. `tool_handler(instructions)`, rusqlite, FTS5 `snippet`/`bm25`). | PASS |
| II. Local-only, read-only | `rmcp` without HTTP features; `deny.toml` bans HTTP/TLS crates; `sandbox-exec` no-network test (R19). Snapshot copy opened read-only; hash test (SC-004). Seven read-only tools; `serve` opens the index read-only and refreshes via a child `sync` process (R16). Scope applied at every sync (R8). App dir `0700`, files `0600` (R17). | PASS |
| III. Untrusted message text | Dedicated `text`/`snippet` fields; instructions and every tool description state the rule (contracts/mcp-tools.md). One `page::bound` for all tools (R13). Audit lines carry no message text (R14). | PASS |
| IV. Tests prove behaviour | Each FR maps to a named test file (Project Structure below); synthetic fixture only (R20); dedicated privacy tests for every Principle II guarantee. Real-database steps are owner-run. | PASS |
| V. Canonical structure | `src/{source,index,mcp,cli}`; `source → index`, `mcp → index`, `cli → {mcp, index, source}`; no other edges. Effects only in `source`, `index` storage code, `mcp` server entry, `cli`. Audit file owned by `cli`, record written at the `mcp` entry point (R14). | PASS |

Post-design re-check (after Phase 1): PASS — data-model.md and contracts add no new layer, table
or dependency beyond the list above.

## Project Structure

### Documentation (this feature)

```text
specs/001-whatsapp-mcp-server/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── mcp-tools.md
│   ├── cli.md
│   └── config.md
├── checklists/requirements.md
└── tasks.md              # /speckit-tasks
```

### Source Code (repository root)

```text
Cargo.toml                # single package, bin "wa-mcp"
Cargo.lock
deny.toml
README.md
src/
├── lib.rs                # pub mod source, index, mcp, cli (for tests and benches)
├── main.rs               # clap parse → cli::run
├── source/               # locate, snapshot, schema guard, decode → index::Source* structs
│   ├── mod.rs
│   ├── mapping.rs        # every source table/column name, required/optional set, type codes
│   ├── locate.rs         # known paths, override, own JID from plist
│   ├── snapshot.rs       # copy + quick_check + retry + cleanup guard
│   ├── schema.rs         # schema guard
│   └── decode.rs         # rows → SyncBatch (names, senders, media, deletions)
├── index/                # index schema, sync apply, queries; no MCP types
│   ├── mod.rs            # open (read-only / writer), pragmas, schema_version
│   ├── schema.rs         # DDL + FTS triggers
│   ├── rows.rs           # SourceChat, SourcePerson, SourceMessage, SyncBatch, Scope
│   ├── sync.rs           # incremental apply, full rebuild + carry-over, scope removal, lock
│   ├── time.rs           # Cocoa→Unix, to_iso (local offset), date parsing
│   ├── chatref.rs        # ChatRef resolution with candidates
│   ├── fts_query.rs      # user query → FTS5 expression
│   └── query/            # chats, messages, search, context, contacts, stats, status
├── mcp/                  # rmcp server, tool param/output types, cursors, bounding, audit write
│   ├── mod.rs            # serve(): stdio, startup child sync
│   ├── server.rs         # #[tool_router] / #[tool_handler(instructions)]
│   ├── types.rs          # params + outputs (serde + schemars)
│   ├── cursor.rs
│   └── page.rs           # the single bounding function
└── cli/                  # clap commands, config, install, audit file, launch agent
    ├── mod.rs
    ├── config.rs
    ├── paths.rs          # app dir, modes 0700/0600
    ├── doctor.rs
    ├── sync.rs           # orchestrates source → index; exit codes; --watch
    ├── serve.rs
    ├── install.rs        # Claude Desktop merge, Claude Code, launch agent
    ├── query.rs          # chats, search
    ├── config_cmd.rs
    └── purge.rs
examples/
└── make_fixture.rs       # writes a synthetic ChatStorage for manual runs (#[path] to tests/support)
tests/                    # one file per task so parallel tasks own disjoint files (tasks.md)
├── support/              # synthetic fixture generator (+ helpers)
├── fixture_smoke.rs, cli_help.rs
├── source_snapshot.rs    # FR-001/002, SC-004, concurrent-writer consistency
├── source_schema.rs      # FR-003
├── source_decode.rs      # FR-004..008
├── sync_full.rs          # FR-009 carry-over, FR-012/013, scope at sync
├── sync_incremental.rs   # FR-010/011, FR-015 property test, FR-009 retention
├── query_chats.rs        # FR-016, FR-024
├── query_search.rs       # FR-018 (accents, ranking, paging)
├── query_context.rs      # FR-019
├── query_messages.rs     # FR-017, FR-024, FR-025
├── query_contacts.rs     # FR-020
├── query_stats.rs        # FR-021
├── query_status.rs       # FR-022
├── tools_search.rs, tools_chats.rs, tools_stats.rs, tools_status.rs
│                         # tool JSON (insta), FR-026, FR-037, FR-038, FR-039, FR-029 child sync
├── e2e_serve.rs          # stdio handshake, seven tools, audit per call
├── cli_sync.rs, cli_sync_watch.rs, cli_doctor.rs, cli_query.rs, cli_install.rs,
│   cli_install_agent.rs, cli_config.rs, cli_purge.rs   # FR-014, FR-027, FR-028, FR-030..033
└── privacy_scope.rs, privacy_runtime.rs, privacy_tools.rs
                          # FR-029 read-only, FR-034..036, FR-040, SC-005, SC-006 (sandbox-exec)
benches/
├── search.rs             # SC-001
└── sync.rs               # SC-002, SC-003
```

**Structure Decision**: one Cargo package at the repository root with the four constitutional
modules. Integration tests per functional area run against the public module APIs and the binary;
unit tests for pure functions (`time`, `fts_query`, `cursor`, `page`) live next to the code. A lib
target (`src/lib.rs` re-exporting the four modules) lets integration tests and benches call module
APIs; `main.rs` stays a thin entry point.

## Complexity Tracking

No constitution violations to justify.
