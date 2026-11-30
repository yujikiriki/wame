# Contract: what wame-tray runs, and how it reads the results

This is the complete list. Any other invocation of `wame` is a contract change, and under
constitution 1.1.0 (Principle V) it needs a spec change.

| Job | argv | stdout used | Success | Mapped failures |
|---|---|---|---|---|
| Status | `wame status --json` | one JSON object ([cli-status.md](cli-status.md)) | exit 0 and it parses | NotBuilt, Failed, Unexpected (exit 0 but unparseable) |
| Sync | `wame sync` | ignored | exit 0 | Busy, NotBuilt (not expected from sync), Failed (exit 1–4) |
| FullSync | `wame sync --full` | ignored | exit 0 | Busy, Failed |
| Doctor | `wame doctor` | `name: ok` / `name: FAIL detail` lines | always parsed; exit 0 or 1 | Failed only if no check line parses |
| ConfigPath | `wame config --path` | one path line | exit 0; Finder opens the parent dir | Failed |

Matching on stderr is substring-based and case-sensitive:

- `another sync is running` → **Busy**. Pinned by FR-013's test in `crates/wame/tests/cli_sync.rs`.
- `The index has not been built yet` → **NotBuilt**. Pinned by `cli_status.rs`.
- Otherwise, a non-zero exit → **Failed**: the first non-empty stderr line, with a leading
  `error: ` removed if present (wame prints none today), at most 80 characters.

**Locating the binary**:
1. `WAME_BIN`, if set and the file exists.
2. `<dir of wame-tray>/wame`.
3. The first `wame` on `PATH`.
4. Otherwise **NotFound**.

**Process hygiene**:
- `stdin` is null and `stdout`/`stderr` are captured.
- No working-directory or environment changes beyond what is inherited.
- No timeouts: sync can take minutes, and the menu stays responsive because jobs run on worker
  threads.

The one other process the tray starts is `/usr/bin/open <dir>`, for "Open data folder".

## Launch modes

The command list above is unchanged. SyncOnce runs only `wame sync`.

| Mode | When | Behaviour |
|---|---|---|
| Menu | default (no `--sync-once` argument) | unchanged: menu-bar icon, menu, five jobs |
| SyncOnce | any argument equals `--sync-once` | no event loop, no tray icon, no menu, no window; locate `wame` (same order); run `wame sync` (stdin null, stdout/stderr captured and dropped); exit with its exit code; `wame` not found → exit 1 |

Unknown arguments are ignored. A running Menu instance is not affected. If a sync is already running, `wame sync` reports `another sync is running` and the one-shot instance exits with that code.

The scheduled job starts this mode as `open -n -g /Applications/Wame.app --args --sync-once`, so macOS treats Wame as the responsible app for Full Disk Access. This mode writes no files and opens no network connections.
