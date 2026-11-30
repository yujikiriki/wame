# Contract: `wame install` changes and `wame uninstall`

Amends [001 cli.md](../../001-whatsapp-mcp-server/contracts/cli.md). The implementation task copies the
final text into that file (synopsis, `install` section, new `uninstall` section).

```
wame install [--claude-desktop] [--claude-code] [--launch-agent] [--login-item] [--yes]
wame uninstall [--purge] [--yes]
```

## Executable path

`install` uses `canonicalize(current_exe())`. Every path it writes (Claude Desktop, Claude Code, plists)
is that canonical path, so running it through `/usr/local/bin/wame` writes
`/Applications/Wame.app/Contents/MacOS/wame`.

**In an app** means: the canonical path matches `<…>/<name>.app/Contents/MacOS/<file>`. The app path is
`<…>/<name>.app`.

## `install` — changed steps

5. `--launch-agent`: write `~/Library/LaunchAgents/dev.wame.sync.plist` with `StartInterval = 900` and
   - in an app: `ProgramArguments = ["/usr/bin/open", "-n", "-g", <app>, "--args", "--sync-once"]`;
   - otherwise: `ProgramArguments = [<abs path>, "sync"]` (unchanged).

   Then load it with `launchctl` (unchanged).
5a. `--login-item` (new):
   - not in an app → print `--login-item needs wame to run from inside Wame.app` to stderr and exit 1
     **before step 1** (nothing changed, no prompt);
   - in an app → write `~/Library/LaunchAgents/dev.wame.tray.plist`: `Label = "dev.wame.tray"`,
     `ProgramArguments = ["/usr/bin/open", "-n", "-g", <app>]`, `RunAtLoad = true`,
     `LimitLoadToSessionType = "Aqua"`, `AssociatedBundleIdentifiers = ["dev.wame.tray"]`; new file mode
     `0600`, existing file keeps its mode; then `launchctl bootout gui/<uid>/dev.wame.tray` (errors
     ignored) and `launchctl bootstrap gui/<uid> <plist>`. Prints `Login item: <plist>`.

`WAME_TEST` set → launchctl steps are skipped (as today).

## `uninstall` (new)

1. Print what will be removed, then `Continue? [y/N]` unless `--yes`. Anything but `y` → exit 1, nothing
   changed.
2. Claude Desktop: if the config exists and has `mcpServers.whatsapp`, back it up to `.bak-<unix-ts>`
   (same rules as install) and write it without that key, atomically, keeping every other key; otherwise
   print `Claude Desktop: nothing to remove`. Malformed JSON → report, leave untouched, continue, exit 1
   at the end.
3. Claude Code: `claude mcp remove whatsapp` when `claude` is on PATH (a failure is reported, not fatal);
   else print that command.
4. For `dev.wame.sync` and `dev.wame.tray`: `launchctl bootout gui/<uid>/<label>` (errors ignored), then
   delete `~/Library/LaunchAgents/<label>.plist` if present.
5. Quit the running menu-bar app: `/usr/bin/pkill -x wame-tray -U <uid>` (exit status 1 = none running,
   ignored).
6. `--purge`: take the index lock like `purge` (busy → `another sync is running`, exit 1, before any
   deletion in this step); refuse if the app dir is a symlink; remove the whole app dir (index, snapshots,
   audit log, `config.toml`, the dir). Without `--purge`: print `Kept: <app dir>`.
7. Print one line per removed item and `Claude must be restarted.`

Exit: 0 when every step succeeded or had nothing to do; 1 otherwise (each failure printed).
`WAME_TEST` set → launchctl and pkill are skipped, and each skipped call prints
`skipped (test): <command line>`.
