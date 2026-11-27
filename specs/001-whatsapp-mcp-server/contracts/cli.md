# Contract: command line (`wa-mcp`)

All human output goes to stdout except in `serve`, where stdout carries MCP frames only and logs go
to stderr. `--json` output uses the same shapes as [mcp-tools.md](mcp-tools.md).

```
wa-mcp doctor
wa-mcp sync [--full] [--watch [--every <dur>]]      # dur: e.g. 15m (default), 1h
wa-mcp serve
wa-mcp install [--claude-desktop] [--claude-code] [--launch-agent] [--yes]
wa-mcp chats [--query Q] [--json]
wa-mcp search QUERY [--chat C] [--after D] [--before D] [--json]
wa-mcp config [--path]
wa-mcp purge [--yes]
```

## `doctor`

Prints one line per check, `ok` or `FAIL` with the fix:

1. WhatsApp database found (lists the locations tried; fix: set `source.path`).
2. Readable, checked with a plain file read (never SQLite) (permission denied → Full Disk Access
   steps for the current terminal app; opens
   `x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles`).
3. Layout: takes a snapshot with the same code as `sync`, runs the schema guard on the copy, then
   deletes the copy; required items present; lists missing optional items as warnings. WhatsApp's
   own files are never opened with SQLite (FR-002).
4. Index: exists, `schema_version` current, `PRAGMA quick_check` ok, age.

Exit 0 when all required checks pass, 1 otherwise.

## `sync`

Exit codes (FR-014): 0 success · 2 access denied · 3 schema mismatch · 4 snapshot inconsistent
after 3 attempts · 1 other (including "another sync is running"). Prints a summary: chats,
messages added/updated/removed, warnings, duration. `--watch` loops in the foreground, sleeping
`--every` between runs, and keeps going after a failed run.

## `serve`

See [mcp-tools.md](mcp-tools.md). Startup sync per FR-029 / research R16.

## `install`

With neither `--claude-desktop` nor `--claude-code`, both are selected.

1. Print the first-run notice and ask `Continue? [y/N]` unless `--yes`. Anything but `y` exits 1
   without changing anything.
2. Create the app dir (`0700`) and a default `config.toml` (`0600`) if missing.
3. Claude Desktop: back up `~/Library/Application Support/Claude/claude_desktop_config.json` to
   `.bak-<unix-ts>`, then set `mcpServers.whatsapp = {"command": <abs path>, "args": ["serve"]}`,
   keeping every other key. Missing file → created. Malformed JSON → exit 1, file untouched.
4. Claude Code: run `claude mcp add whatsapp -- <abs path> serve` if `claude` is on PATH, else print
   it.
5. `--launch-agent`: write `~/Library/LaunchAgents/dev.wa-mcp.sync.plist`
   (`ProgramArguments = [<abs path>, "sync"]`, `StartInterval = 900`) and load it with `launchctl`.
6. Print what was done and that Claude must be restarted.

First-run notice text (intent): "Message text that Claude reads through this tool is sent to the
model provider as part of your conversation. Excluded chats are never sent. Continue?"

## `chats`, `search`

Same filters as `list_chats` / `search_messages` (unbounded: the CLI is not an MCP caller). Table
via `comfy-table`, or JSON lines with `--json`. Exclusions apply (they are never in the index).

## `config`

Prints the effective configuration (file values merged over defaults) as TOML and the paths of the
app dir, config, index, audit log and detected source. `--path` prints only the config path.

## `purge`

Asks `Delete index, snapshots and audit log? [y/N]` unless `--yes`; deletes `index.db*`,
`index.lock`, `audit.jsonl` and any leftover snapshot directories; keeps `config.toml`. Exit 0.
