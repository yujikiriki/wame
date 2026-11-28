# Data model: wame-tray

All of this lives in the tray's memory only. It persists nothing, per FR-031.

## StatusSnapshot (parsed from `wame status --json`)

| Field | Type | Source | Used for |
|---|---|---|---|
| `last_sync_at` | `Option<String>` (ISO) | `SyncStatus.last_sync_at` | not shown (the age is enough) |
| `index_age_seconds` | `i64` | `SyncStatus.index_age_seconds` | the "12 min ago" age |
| `chats` | `i64` | `SyncStatus.chats` | the count |
| `messages` | `i64` | `SyncStatus.messages` | the count |
| `warnings` | `Vec<String>` | `SyncStatus.warnings` | the count is appended as " · N warnings" when non-zero |

Fields the tray doesn't use are ignored (serde default behaviour, no `deny_unknown_fields`), so an
additive change to the CLI doesn't break it.

## Job (closed enum, the command whitelist)

`Status` runs `status --json`, `Sync` runs `sync`, `FullSync` runs `sync --full`, `Doctor` runs
`doctor`, and `ConfigPath` runs `config --path`. No variant takes free-form arguments, which enforces
FR-021.

## Outcome (the result of running a Job)

- `Ok { stdout }`
- `Busy`: stderr contains `another sync is running`
- `NotBuilt`: stderr contains `The index has not been built yet`
- `NotFound`: the binary wasn't located, or spawning failed with `NotFound`
- `Failed { line }`: the first non-empty stderr line, with `error: ` stripped, at most 80 characters
- `Unexpected`: a `Status` job exited 0 but stdout didn't parse

## DoctorReport

`Vec<Check { name: String, ok: bool, detail: String }>`, from the `name: ok|FAIL detail` lines.
Unknown lines are ignored. For `name == "readable" && !ok`, the detail shown is replaced with the
tray's advice (FR-028).

## TrayState

```
binary:      Option<PathBuf>               # None → NotFound state
status:      StatusLine                    # Snapshot(StatusSnapshot) | NotBuilt | NotFound | Unexpected | Error(String) | Loading
running:     Option<Job>                   # Some → busy
outcome:     Option<OutcomeLine>           # None before the first user action
doctor:      Vec<Check>                    # failures shown under the outcome line; cleared when a new action starts
next_refresh: Instant
status_inflight: bool                      # a Status job is running; never start a second one (review of T014)
refresh_pending: bool                      # a Sync/FullSync/Doctor finished while a Status was in flight; run one more Status when it returns (review of T017)
```

### Transitions

| Event | Precondition | Effect |
|---|---|---|
| Start | — | `binary = locate(...)`. If `None`: status = NotFound and every action disabled. Otherwise run `Status` (not user-visible: `running` stays `None`, it doesn't block actions), and `next_refresh = now + 60s`. |
| Refresh tick (`now >= next_refresh`) | `running == None` and `!status_inflight` | run `Status` and set `status_inflight`; `next_refresh = now + 60s` |
| Refresh tick | `status_inflight` | skip; `next_refresh = now + 60s` |
| Refresh tick | `running == Some(_)` | skip; `next_refresh = now + 60s` (FR-025) |
| User: Sync / FullSync / Doctor | `running == None` and the binary is present | `running = Some(job)`, outcome = "Syncing…" or "Running doctor…", doctor cleared, items disabled |
| User: same | `running == Some(_)` | ignored (the items are disabled anyway) |
| Job done (Sync/FullSync) | — | `running = None`; outcome from the Outcome (Ok → "Sync finished", Busy → "Sync already running", NotBuilt → "Index not built", Failed → the line, or "wame failed" when wame printed no non-empty error line); then an immediate `Status` refresh. If `status_inflight` is set, that read may predate the sync, so set `refresh_pending` instead and start the refresh when it returns. |
| Job done (Doctor) | — | `running = None`; outcome = the summary; `doctor` = the failures; refresh |
| Status done | — | `status_inflight = false`; status = Snapshot, NotBuilt, NotFound, Unexpected or Error(line). `outcome` is untouched (clarify Q2). |
| Status done | `refresh_pending` and the binary is present | as above, then `refresh_pending = false`, run `Status` and set `status_inflight` (FR-025: one refresh after the action, reading the post-action index) |
| User: Open data folder | the binary is present (a sync or doctor may be running) | run `ConfigPath` in the background, like `Status`: `running`, `outcome` and `doctor` are untouched, so it never disables Sync or Doctor and never erases "Syncing…" or an earlier failure (review of T019) |
| ConfigPath done | — | Ok with a parent directory → run `open <parent>` (the only non-wame process; one argument, no shell; it opens Finder and writes nothing). Ok with no parent (empty output) → "wame failed"; any other outcome → its FR-027 phrase. The failure phrase replaces the outcome line only when `running == None`; while a sync or doctor runs it is dropped, since that job's own outcome follows. |
| User: Quit | — | exit the event loop. A running child is not killed (FR-030). |

The tray has no automatic sync transition at all (FR-033).

### Menu rendering (pure: `render(&TrayState) -> Vec<Line>`)

1. The status line (disabled):
   - Snapshot: `Last sync <age> · <chats> chats · <messages> messages`, with thousands separators.
   - Loading: `Checking…`. NotBuilt: `Index not built`.
   - NotFound: `wame not found — set WAME_BIN`. Unexpected: `Unexpected output from wame`.
   - Error: its line.
2. The outcome line (disabled), shown only when `outcome` is `Some`. Then the doctor FAIL lines
   (disabled): `✗ <name>: <detail>`.
3. A separator, then `Sync now`, `Full resync` and `Run doctor`, enabled iff `running == None &&
   binary.is_some()`.
4. A separator, then `Open data folder` (enabled iff the binary is present), then `Quit` (always
   enabled).

Age: `< 60 s` → "just now"; `< 3600` → "N min ago"; `< 86400` → "N h ago"; otherwise "N d ago",
using integer division.

## TrayConfig (pure constants, pinned by tests; analyze E1)

| Field | Value | FR |
|---|---|---|
| `activation_policy` | Accessory (no Dock icon, no window) | FR-020 |
| `autosave_name` | `"dev.wame.tray"` | FR-032 (keeps its position) |
| `icon_templated` | `true` | FR-032 (adapts to light and dark) |
| `icon_size` | `36` | FR-032 |
| `icon_scale` | `2.0` | FR-032 |

`main.rs` takes every one of these from `TrayConfig::default()` and uses no literals. `tests/guarantees.rs`
enforces this.

## Guarantees (Principle II applied to the tray; each has a dedicated test)

- **No network**: the tray's dependency tree, from `cargo metadata`, contains none of the crates
  `deny.toml` bans, and `cargo deny check bans` covers the workspace.
- **Writes no files**: the tray's source contains no `fs::write`, `File::create`, `OpenOptions`,
  `create_dir` or `rename` (a source-scan test). Children get `stdin(Stdio::null())`, and their output
  is captured, not redirected to files.
- **No message text**: it runs no command that outputs message text. `chats` and `search` aren't in
  the `Job` enum.
