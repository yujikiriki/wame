# Quickstart: validating wa-mcp

Validation guide for [spec.md](spec.md). Contracts: [MCP tools](contracts/mcp-tools.md),
[CLI](contracts/cli.md), [config](contracts/config.md). Data: [data-model.md](data-model.md).

## Prerequisites

- macOS on Apple Silicon, Rust stable ≥ 1.89, `cargo-deny` installed.
- Automated checks use only the synthetic fixture. Steps marked **owner** touch the real WhatsApp
  database and are run by the owner only.

## 1. Gate (every change)

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check bans
```

Expected: all pass; `cargo deny` reports no banned HTTP/TLS crate (SC-006, FR-034).

## 2. Index a synthetic history (Story 1)

`cargo test --test source_snapshot --test source_schema --test source_decode --test sync_full
--test cli_sync --test cli_doctor` builds fixture databases, runs the snapshot, schema guard and
full sync, and checks: every in-scope chat and message indexed; source and WAL hashes unchanged
(SC-004); a fixture missing a required column fails with exit code 3 and the old index intact; a
fixture missing optional columns indexes with warnings.

Manual run against a fixture. `wa-mcp` reads `$HOME`, so give it a temporary home and a
`config.toml` whose `source.path` is the fixture database. Set `RUSTUP_HOME` and
`CARGO_HOME` from the real home before overriding `HOME`: `cargo` is a rustup proxy
and does not find a toolchain when those directories move with `HOME`.

`make_fixture` writes `group.net.whatsapp.WhatsApp.shared.plist` beside the database.
Sync reads it from
`$HOME/Library/Group Containers/group.net.whatsapp.WhatsApp.shared/Library/Preferences/`.
Copy it there; otherwise sync warns `preferences plist missing`. The fixture includes
one unknown message type, so sync also warns `unknown message type code 99 (1 message)`.

```bash
T=$(mktemp -d)
mkdir -p "$T/home/Library/Application Support/wa-mcp" \
  "$T/home/Library/Group Containers/group.net.whatsapp.WhatsApp.shared/Library/Preferences" \
  "$T/fixture"
WA_FIXTURE=$(cargo run --example make_fixture -- --messages 1000 --out "$T/fixture")
printf '[source]\npath = "%s"\n' "$WA_FIXTURE" \
  > "$T/home/Library/Application Support/wa-mcp/config.toml"
cp "$T/fixture/group.net.whatsapp.WhatsApp.shared.plist" \
  "$T/home/Library/Group Containers/group.net.whatsapp.WhatsApp.shared/Library/Preferences/group.net.whatsapp.WhatsApp.shared.plist"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME="$rustup_home" CARGO_HOME="$cargo_home" HOME="$T/home" cargo run -- sync
RUSTUP_HOME="$rustup_home" CARGO_HOME="$cargo_home" HOME="$T/home" cargo run -- chats
RUSTUP_HOME="$rustup_home" CARGO_HOME="$cargo_home" HOME="$T/home" cargo run -- search reunion
```

Expected: `sync` exits 0 with `chats: 4` and `messages added: 1000`. `chats` lists
Ana Pérez, Familia, and Difusión; the archived chat is omitted. `search reunion`
prints a snippet containing `[reunión]`.

## 3. MCP over stdio (Stories 2, 3, 5)

`cargo test --test e2e_serve` spawns `wa-mcp serve` against a fixture index, performs the MCP
`initialize` handshake, lists tools (expects exactly the seven), calls each tool, and checks the
audit log has one line per call and no message text.

## 4. Privacy (Story 4)

`cargo test --test privacy_scope --test privacy_runtime --test privacy_tools` with a config excluding one chat and one contact: no trace of the
excluded chat or the contact's direct chat in any of the seven tools or `chats`/`search`; the
contact's group messages still present; `serve` never writes the index; a `sandbox-exec`
`(deny network*)` run of `sync` and `serve` succeeds (SC-005, SC-006).

## 5. Freshness (Story 6)

`cargo test --test sync_incremental`: property test — random sequences of inserts, edits, deletes
for everyone and deletes for me; incremental sync equals full rebuild over the same previous index
(FR-015); retained text of deleted messages survives both (FR-009).

## 6. Performance (SC-001..003, developer's Apple Silicon Mac)

```bash
cargo bench --bench search   # 1M-message fixture; SC-001, see measurements.md
cargo bench --bench sync     # full < 5 min (SC-002); incremental after 1,000 new < 5 s (SC-003)
```

SC-002 and SC-003 pass when the sync bench prints `met=yes`. SC-001's pooled p95 on
this fixture stays above 200 ms because the token `mensaje` is in every row; the
owner accepted that limit (see [measurements.md](measurements.md)). Rare queries stay
under 200 ms. `Gnuplot not found, using plotters backend` is not a failure.

## 7. Claude end to end (SC-007, SC-008) — owner

```bash
cargo build --release
./target/release/wa-mcp doctor     # all ok with Full Disk Access (SC-008)
./target/release/wa-mcp sync
./target/release/wa-mcp install    # confirm the notice; restart Claude Desktop
```

In Claude: confirm the seven tools are listed and ask the six sample questions from spec input
§1.4.

## 8. Schema recon (Milestone 0) — owner

```bash
D=$(mktemp -d); SRC="$HOME/Library/Group Containers/group.net.whatsapp.WhatsApp.shared"
cp "$SRC"/ChatStorage.sqlite-wal "$SRC"/ChatStorage.sqlite "$SRC"/ChatStorage.sqlite-shm "$D"/
sqlite3 -readonly "$D/ChatStorage.sqlite" .schema > schema.txt; rm -r "$D"
```

Always on a copy, never the live file. Compare with `src/source/mapping.rs`; correct names, the
optional set and type codes there. Commit only the schema text (no data) if desired.
