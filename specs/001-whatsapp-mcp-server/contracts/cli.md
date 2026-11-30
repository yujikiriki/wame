# Contract: command line (`wame`)

All human output goes to stdout except in `serve`, where stdout carries MCP frames only and logs go
to stderr. `--json` output uses the same shapes as [mcp-tools.md](mcp-tools.md).

```
wame doctor
wame sync [--full] [--watch [--every <dur>]]      # dur: e.g. 15m (default), 1h
wame status [--json]
wame serve
wame install [--claude-desktop] [--claude-code] [--launch-agent] [--login-item] [--yes]
wame uninstall [--purge] [--yes]
wame chats [--query Q] [--json]
wame search QUERY [--chat C] [--after D] [--before D] [--json]
wame config [--path]
wame purge [--yes]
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

## `status`

Reads the index read-only. It never takes the sync lock, never syncs, and writes nothing.

Human output (stdout, exit 0):

```
last sync: 2026-11-28T14:02:11Z (12 min ago)
newest message: 2026-11-28T13:58:40Z
oldest message: 2019-03-02T09:11:05Z
chats: 40
messages: 1200
warning: <stored warning text>          # one line per stored warning, omitted when none
```

- Times are printed exactly as stored (`SyncStatus` timestamp strings).
- The age uses the same buckets as the tray: just now, N min, N h, N d ago. It comes from
  `index_age_seconds`.
- A missing newest or oldest time prints `-`.

`--json` (stdout, exit 0) is one line holding exactly one JSON object: the serde serialisation of
`mcp::types::SyncStatus`, the same object `get_sync_status` returns in `structuredContent`
([mcp-tools.md](mcp-tools.md)), with no runtime warnings merged in.

```json
{"last_sync_at":"2026-11-28T14:02:11Z","newest_message_at":"…","oldest_message_at":"…","chats":40,"messages":1200,"index_age_seconds":733,"warnings":[]}
```

An insta snapshot test pins the key set and the key order. The test redacts the volatile values.

Errors go to stderr and exit 1, for both forms. stderr is the message text below. These are the
same constants the MCP tool uses (`src/mcp/server.rs`). Tests assert them verbatim.

| Condition | stderr |
|---|---|
| `index.db` is missing or zero-length, or `meta.last_sync_unix` is absent | `The index has not been built yet. Run: wame sync` |
| older schema version | `The index format is older than this version. Run: wame sync --full` (`OLD_INDEX`) |
| unreadable | `The index could not be read. Run: wame sync` (`READ_FAILED`) |
| bad stored message time | `A stored message time could not be formatted. Run: wame sync --full` (`BAD_TIME`) |
| bad stored sync time | `The stored sync time is not usable. Run: wame sync --full` (`BAD_SYNC_TIME`) |
| bad stored warnings | `The stored warnings are not usable. Run: wame sync --full` (`BAD_WARNINGS`) |

## `serve`

See [mcp-tools.md](mcp-tools.md). Startup sync per FR-029 / research R16.

## `install`

With neither `--claude-desktop` nor `--claude-code`, both are selected.

`<abs path>` below is `canonicalize(current_exe())`, so a run through a symlink such as
`/usr/local/bin/wame` writes the real path. **In an app** means that path matches
`<…>/<name>.app/Contents/MacOS/<file>`; `<app>` is then `<…>/<name>.app`.

`--login-item` when not in an app: print `--login-item needs wame to run from inside Wame.app` to
stderr and exit 1 before step 1 (no prompt, nothing changed).

1. Print the first-run notice and ask `Continue? [y/N]` unless `--yes`. Anything but `y` exits 1
   without changing anything.
2. Create the app dir (`0700`) and a default `config.toml` (`0600`) if missing.
3. Claude Desktop: back up `~/Library/Application Support/Claude/claude_desktop_config.json` to
   `.bak-<unix-ts>`, then set `mcpServers.whatsapp = {"command": <abs path>, "args": ["serve"]}`,
   keeping every other key. Missing file → created. Malformed JSON → exit 1, file untouched.
4. Claude Code: run `claude mcp add whatsapp -- <abs path> serve` if `claude` is on PATH, else print
   it.
5. `--launch-agent`: write `~/Library/LaunchAgents/dev.wame.sync.plist` with `StartInterval = 900`
   and `ProgramArguments = ["/usr/bin/open", "-n", "-g", <app>, "--args", "--sync-once"]` in an app,
   else `[<abs path>, "sync"]`, and load it with `launchctl`.
5a. `--login-item` (in an app): write `~/Library/LaunchAgents/dev.wame.tray.plist` (`Label =
   "dev.wame.tray"`, `ProgramArguments = ["/usr/bin/open", "-n", "-g", <app>]`, `RunAtLoad = true`,
   `LimitLoadToSessionType = "Aqua"`, `AssociatedBundleIdentifiers = ["dev.wame.tray"]`; mode `0600`
   when new, an existing file keeps its mode), then `launchctl bootout gui/<uid>/dev.wame.tray`
   (errors ignored) and `launchctl bootstrap gui/<uid> <plist>`. Prints `Login item: <plist>`.
6. Print what was done and that Claude must be restarted.

First-run notice text (intent): "Message text that Claude reads through this tool is sent to the
model provider as part of your conversation. Excluded chats are never sent. Continue?"

## `uninstall`

1. Print what will be removed, then `Continue? [y/N]` unless `--yes`. Anything but `y` exits 1
   without changing anything.
2. Claude Desktop: if the config has `mcpServers.whatsapp`, back it up to `.bak-<unix-ts>` (same rules
   as install) and write it without that key, atomically, keeping every other key; otherwise print
   `Claude Desktop: nothing to remove`. Malformed JSON → reported, file untouched, continue, exit 1 at
   the end.
3. Claude Code: `claude mcp remove whatsapp` if `claude` is on PATH (a failure is reported, not fatal),
   else print it.
4. For `dev.wame.sync` and `dev.wame.tray`: `launchctl bootout gui/<uid>/<label>` (errors ignored),
   then delete `~/Library/LaunchAgents/<label>.plist` if present.
5. Quit the menu-bar app: `/usr/bin/pkill -x wame-tray -U <uid>` (exit 1 = none running, ignored).
6. `--purge`: take the index lock like `purge` (held → `another sync is running`, exit 1, nothing
   deleted in this step); refuse if the app dir is a symlink; remove the whole app dir (index,
   snapshots, audit log, `config.toml`, the dir). Without `--purge`: print `Kept: <app dir>`.
7. Print one line per removed item and `Claude must be restarted.`

Exit 0 when every step succeeded or had nothing to do, else 1 (each failure printed). With
`WAME_TEST` set, launchctl and pkill are skipped and each prints `skipped (test): <command line>`.

## `chats`, `search`

Same filters as `list_chats` / `search_messages` (unbounded: the CLI is not an MCP caller). Table
via `comfy-table`, or JSON lines with `--json`. Exclusions apply (they are never in the index).

## `config`

Prints the effective configuration (file values merged over defaults) as TOML and the paths of the
app dir, config, index, audit log and detected source. `--path` prints only the config path.

## `purge`

Asks `Delete index, snapshots and audit log? [y/N]` unless `--yes`; deletes `index.db*`,
`index.lock`, `audit.jsonl` and any leftover snapshot directories; keeps `config.toml`. Exit 0.
