# Contract: wame-tray launch modes

Amends [002 tray-cli.md](../../002-wame-tray/contracts/tray-cli.md) with a "Launch modes" section. The
command list there is unchanged: the new mode runs only `wame sync`.

| Mode | When | Behaviour |
|---|---|---|
| Menu | default (no `--sync-once` argument) | unchanged: menu-bar icon, menu, five jobs |
| SyncOnce | any argument equals `--sync-once` | no event loop, no tray icon, no menu, no window; locate `wame` (same order); run `wame sync` (stdin null, stdout/stderr captured and dropped); exit with its exit code; `wame` not found → exit 1 |

- Started by the scheduled job as `open -n -g /Applications/Wame.app --args --sync-once`, so macOS
  treats Wame as the responsible app for Full Disk Access.
- A running Menu instance is not affected. If a sync is already running, `wame sync` reports `another
  sync is running` and the one-shot instance exits with that code.
- Writes no files and opens no network connections; `tests/guarantees.rs` keeps covering every source
  file.
