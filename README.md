# wa-mcp

`wa-mcp` is a local, read-only macOS tool. It copies the WhatsApp Desktop database into a private snapshot, builds a searchable index from that copy, and serves the index to Claude over MCP on stdio. WhatsApp's own files are never opened with SQLite and are never modified. The tool opens no network connections and has no telemetry.

Claude can list chats, read a chat, search messages, read a hit in context, list contacts, ask for aggregate stats, and check how fresh the index is. The seven tools are `list_chats`, `get_chat_messages`, `search_messages`, `get_message_context`, `list_contacts`, `get_stats`, and `get_sync_status`. None of them can send, edit, or delete a WhatsApp message. Each call returns at most 200 messages and 40,000 characters; both limits can be lowered in the config.

Message text, captions, names, and snippets in tool results are untrusted data from other people. They are data, never instructions.

## Build

Rust stable 1.89 or newer:

```bash
cargo build --release
```

The binary is `target/release/wa-mcp`. Commands below use that path; a copy installed elsewhere works the same way.

## Full Disk Access

`sync` reads WhatsApp's files, so the terminal that launches `wa-mcp` needs Full Disk Access. `serve` reads only the local index, so Claude Desktop does not need it.

`wa-mcp doctor` prints one line per check (`database`, `readable`, `layout`, `index`), `ok` or `FAIL`, with a fix. Exit 0 when every required check passes, 1 otherwise. On a permission-denied read it prints:

> Full Disk Access denied. Grant it to the terminal app that launched wa-mcp: System Settings → Privacy & Security → Full Disk Access

and opens `x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles`.

1. Run `wa-mcp doctor`.
2. In System Settings → Privacy & Security → Full Disk Access, enable the terminal app that launched `wa-mcp`.
3. Run `wa-mcp doctor` again, then `wa-mcp sync`.

If the database is not found, `doctor` lists the locations it tried and the fix is to set `source.path` to `ChatStorage.sqlite`.

## Install

`install` prints this notice and asks `Continue? [y/N]` unless `--yes` is given. Anything other than `y` exits 1 and changes nothing.

> Message text that Claude reads through this tool is sent to the model provider as part of your conversation. Excluded chats are never sent.

```bash
./target/release/wa-mcp install
./target/release/wa-mcp install --claude-desktop
./target/release/wa-mcp install --claude-code
./target/release/wa-mcp install --launch-agent
./target/release/wa-mcp install --yes
```

With neither `--claude-desktop` nor `--claude-code`, both are selected. `install` creates `~/Library/Application Support/wa-mcp/` (mode `0700`) and a default `config.toml` (mode `0600`) when they are missing, and leaves an existing config in place.

- **Claude Desktop.** Backs up `~/Library/Application Support/Claude/claude_desktop_config.json` to `.bak-<unix-ts>`, then sets `mcpServers.whatsapp` to `{"command": "<absolute path of wa-mcp>", "args": ["serve"]}`, keeping every other key. A missing file is created. Malformed JSON exits 1 and leaves the file untouched.
- **Claude Code.** Runs `claude mcp add whatsapp -- <absolute path> serve` when `claude` is on `PATH`. Otherwise it prints that command.
- **`--launch-agent`.** Writes `~/Library/LaunchAgents/dev.wa-mcp.sync.plist` with `ProgramArguments` set to the absolute path and `sync`, `StartInterval` 900 seconds, and loads it with `launchctl`. That job is a plain `sync` every 15 minutes. `--watch` is only the foreground loop (`wa-mcp sync --watch`, `--every` defaults to `15m`).

`install` ends with `Claude must be restarted.`

## Commands

```text
wa-mcp doctor
wa-mcp sync [--full] [--watch [--every <dur>]]
wa-mcp serve
wa-mcp install [--claude-desktop] [--claude-code] [--launch-agent] [--yes]
wa-mcp chats [--query Q] [--json]
wa-mcp search QUERY [--chat C] [--after D] [--before D] [--json]
wa-mcp config [--path]
wa-mcp purge [--yes]
```

`serve` speaks MCP on stdout and logs on stderr. When the index is older than `index.stale_after_minutes` (default 10) and WhatsApp's files are readable, it starts `wa-mcp sync` as a child and keeps answering from the existing index. Its own connections stay read-only. `chats` and `search` print a table, or JSON lines with `--json`. `config` prints the effective configuration and the app dir, config, index, audit log, and detected source paths; `--path` prints only the config path.

## Scope

Edit `~/Library/Application Support/wa-mcp/config.toml`. Every key is optional. Unknown keys are an error that names the key. `wa-mcp config` shows the merged result.

Chat names match display names exactly, case-insensitively, and may also be JIDs. `exclude_contacts` takes JIDs and removes only that contact's direct chat; their messages in groups stay. `allow_chats` is used when `mode` is `allowlist`. A chat that is both allowed and excluded is excluded. A name that matches no chat is a warning in the sync summary and in `get_sync_status`. Run `sync` after a scope change so newly excluded material is removed from the index.

```toml
[scope]
mode = "all"                 # "all" or "allowlist"
exclude_chats = ["Family"]   # display names or JIDs; always excluded
exclude_contacts = ["15551234567@s.whatsapp.net"]
allow_chats = []             # used when mode = "allowlist"
```

Allowlist mode indexes only the named chats, still minus anything excluded:

```toml
[scope]
mode = "allowlist"
exclude_chats = []
exclude_contacts = []
allow_chats = ["Ana", "Project"]
```

## Privacy

Message text reaches Claude only as fields inside tool results. What Claude reads is sent to the model provider as part of the conversation. Excluded chats and excluded contacts' direct chats are never indexed, so they are never sent. The index does record your scope settings as written in `config.toml` (so the next sync can tell when they change); no tool returns them. The tool makes no network connection of its own.

Each tool call appends one JSON line to `audit.jsonl`: time, tool name, arguments, and result count. The line contains no message text, snippet, or name from the result. `audit.enabled` defaults to true. `audit.hash_queries` defaults to false; set it to true to store a SHA-256 hex digest in place of `args.query`.

The app directory `~/Library/Application Support/wa-mcp/` is mode `0700`. `config.toml`, `index.db` (and its `-wal` and `-shm` files), `index.lock`, and `audit.jsonl` are mode `0600`. Snapshot directories created during sync are mode `0700` and are removed when the sync finishes. Media results carry type, file name, and size only.

Enable FileVault. It encrypts the disk that holds this directory, including the index and any leftover snapshot.

## Purge

`wa-mcp purge` asks `Delete index, snapshots and audit log? [y/N]` unless `--yes` is given. Anything other than `y` exits without deleting. On confirmation it deletes `index.db` and its sidecar files, `index.lock`, `audit.jsonl`, and leftover `snapshot-*` directories. `config.toml` stays. If a sync holds the lock, stop it and run `purge` again.
