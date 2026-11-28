# Research: wame-tray

Each entry gives the decision, why it was chosen, and the alternatives considered. Facts about
tray-icon 0.27.0 and tao 0.38.0 were checked against their sources in the cargo registry cache and
through Context7 on 2026-11-28.

## T1. Tray library
- **Decision**: `tray-icon` 0.27 with `tao` 0.38 for the event loop.
- **Rationale**: the owner's choice. On macOS it creates a native `NSStatusItem`, and its menus are
  native `NSMenu`s via `muda`.
- **Alternatives**:
  - GPUI: no status-item API.
  - Qt: C++ toolchain and runtime.
  - Tauri: brings a webview.
  - winit instead of tao: works, but tray-icon's examples and macOS activation-policy helpers target tao.

## T2. Calling the CLI
- **Decision**: run the `wame` binary as a subprocess for the five documented commands. Never link the crate.
- **Rationale**:
  - `cli::sync::run` calls `std::process::exit` on exit codes 2, 3 and 4.
  - Keeping `rusqlite`/`rmcp` out of the GUI binary, and GUI dependencies out of the core, is the
    constitution's demonstrated need.
  - Subprocesses inherit the tray's Full Disk Access attribution, as `serve`'s child sync does.
- **Alternatives**:
  - Link `wame` and call `cli::*::run`: exits kill the tray, it prints to stdout, and the two can't
    have different minimum Rust versions.
  - Read the index directly: duplicates schema knowledge.

## T3. Status source
- **Decision**: a new `wame status [--json]`, where `--json` prints `mcp::types::SyncStatus`. Make
  `run_status` public as `pub fn sync_status(path: &Path) -> Result<SyncStatus, String>`.
- **Rationale**:
  - The same type and the same pinned error strings (`NOT_BUILT`, `OLD_INDEX`, `READ_FAILED`,
    `BAD_TIME`, `BAD_SYNC_TIME`, `BAD_WARNINGS`) as the MCP tool.
  - `contracts/cli.md` already says `--json` uses the mcp-tools shapes (E4).
- **Alternatives**: mirroring the struct in the CLI could drift. Parsing `doctor` for the index age
  gives no counts.
- **Note**:
  - Not-built handling has two layers. `cli/query.rs:105-118` counts a missing or zero-length
    `index.db` as not built. `sync_status` returns `NOT_BUILT` when `meta.last_sync_unix` is absent.
    Both print the same text.
  - Server runtime warnings (from `serve`'s startup sync) aren't part of the CLI output, because a
    one-shot process has none.

## T4. Event loop and macOS specifics (tao 0.38, verified)
- `EventLoopBuilder::<UserEvent>::with_user_event().build()`.
- `tao::platform::macos::{EventLoopExtMacOS, ActivationPolicy}`, then
  `event_loop.set_activation_policy(ActivationPolicy::Accessory)` before `run`. This replaces
  `LSUIElement`, so there is no Dock icon.
- Create the `TrayIcon` at `Event::NewEvents(StartCause::Init)`; macOS needs the run loop live.
  Keep it in an `Option` inside the closure, because dropping it removes the icon.
- `MenuEvent::set_event_handler(Some(move |e| proxy.send_event(UserEvent::Menu(e))))`. `UserEvent`
  must be `Send`, so it carries ids and owned data only, never menu handles.
- `ControlFlow::WaitUntil(next_refresh)`. Refresh on `StartCause::ResumeTimeReached`, and keep
  `next_refresh` as state so a menu click doesn't push it back.
- `run` returns `!`, so all setup happens before it.

## T5. Icon (E3)
- **Decision**: draw a 36×36 template glyph as RGBA (black, with alpha coverage) in a pure function.
  Build it with `Icon::from_rgba_with_scale(rgba, 36, 36, 2.0)`, then
  `TrayIconBuilder::with_icon_templated(icon)` and `.with_autosave_name("dev.wame.tray")`.
- **Rationale**:
  - Template images use alpha only and adapt to light and dark menu bars.
  - `with_icon_as_template` is deprecated since 0.26 and would fail `clippy -D warnings`.
  - The autosave name keeps the icon's position between launches.
- **Alternatives**: a committed PNG plus the `png` crate means a decode path and an extra direct
  dependency.

## T6. Binary lookup (R4)
- **Decision**: `WAME_BIN`, then `current_exe().parent()/wame`, then the first `wame` on `PATH`. If
  none exists, show the "not found" state.
- **Rationale**: the same sibling idea as `src/mcp/mod.rs:61`. After `cargo build --release -p wame -p
  wame-tray`, both binaries sit in `target/release/`.
- **Testability**: `locate(override: Option<&OsStr>, exe: &Path, path_var: Option<&OsStr>, exists: impl Fn(&Path)->bool)`
  is pure. `main.rs` passes the real environment.

## T7. Outcome mapping (R2, clarify Q2)
- **Busy**: stderr contains `another sync is running` (from `index::sync::Error::Busy` Display, exit
  1). FR-013 pins it with a test.
- **Not built**: stderr contains `The index has not been built yet`.
- **Not found**: the lookup failed, or spawning gave `NotFound`.
- **Unexpected**: exit 0 but stdout isn't valid status JSON. Shown as "unexpected output from wame".
- **Failed**: any other non-zero exit. Shown as the first non-empty stderr line, with any `error: `
  prefix stripped, truncated to 80 characters.
- Exit codes 2, 3 and 4 from sync count as failed, using their stderr line.

## T8. Doctor (R3, clarify Q1)
- **Parsing**: `^(database|readable|layout|index): (ok|FAIL)(?: (.*))?$` per stdout line. Don't add
  the `regex` crate; parse with `split_once(": ")`. Ignore unknown lines.
- **Summary**: "Doctor: all checks ok", or "Doctor: N check(s) failed". Each FAIL becomes a disabled
  menu line `✗ <name>: <detail>`.
- **readable FAIL**: replace the detail with "Grant Full Disk Access to the app that launched
  wame-tray (System Settings → Privacy & Security)". wame opens the pane itself, and that stays.

## T9. Workspace move facts (from the review)
- `default-members = ["crates/wame"]` keeps `cargo run -- sync`, `cargo run --example make_fixture`
  and `cargo build --release`.
- `resolver = "3"` must be set explicitly in a virtual manifest.
- `[workspace.package] version = "0.1.0", edition = "2024", publish = false`.
  - `publish = false` lets `[licenses.private] ignore = true` skip our own crates, which fixes
    today's "wame is unlicensed" licenses failure.
  - Each package keeps its own `rust-version`.
- The benches' scratch directory moves to `env!("CARGO_TARGET_TMPDIR")`, because otherwise it lands
  in an unignored `crates/wame/target/`. Update `specs/001-whatsapp-mcp-server/measurements.md:30`.
- What is safe to move:
  - `#[path = "../tests/support/mod.rs"]` moves together with the files that use it.
  - insta snapshots resolve through `file!()`. The stale `source:` headers in them are cosmetic.
  - assert_cmd `cargo_bin("wame")` uses `CARGO_BIN_EXE_wame` at runtime.
- Check MSRV drift: `cargo tree -p wame -e normal` before and after adding the tray must be
  identical (R5).

## T10. deny.toml
- `[graph] targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"]`.
- Expected clean:
  - tao: Apache-2.0
  - tray-icon, muda, keyboard-types: MIT OR Apache-2.0
  - objc2, dispatch2: MIT, or Zlib OR Apache-2.0 OR MIT
  - png, fdeflate, miniz_oxide: OR licenses that include an allowed one
  - url/idna and the ICU crates: Unicode-3.0, MIT or Apache
- No banned HTTP/TLS crate is expected. Confirm by running deny, not from this list.

## T11. Terminal lifetime (R10)
- **Decision**: the README tells the user to launch from a shell and keep it open, or to use
  `nohup wame-tray >/dev/null 2>&1 &`.
- Closing the terminal while using `nohup` is an owner check (quickstart §4). The README doesn't
  promise more until the owner has confirmed it.
