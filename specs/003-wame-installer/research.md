# Research: wame installer, release pipeline and download site

Each entry: decision, rationale, alternatives considered.

## R1. How the scheduled background sync runs "through the app" (FR-010)

- **Decision**: from inside an app, `wame install --launch-agent` writes `dev.wame.sync.plist` with
  `ProgramArguments = ["/usr/bin/open", "-n", "-g", "<…/Wame.app>", "--args", "--sync-once"]`, keeping
  `StartInterval = 900`. `open -n` starts a new instance even when the menu-bar instance is running; `-g`
  keeps it in the background; `--args` passes `--sync-once` to the app's executable. Outside an app the
  plist keeps today's `[<wame>, "sync"]`.
- **Rationale**: a LaunchServices launch makes Wame.app the responsible process for privacy (TCC)
  checks, so the child `wame sync` uses Wame's Full Disk Access grant. `sync` is already in the tray's
  allowed command list (Principle V), so no amendment is needed.
- **Alternatives**: launchd runs `Wame.app/Contents/MacOS/wame-tray --sync-once` directly (rejected:
  launchd, not LaunchServices, is then the launcher, and attribution may fall to the bare executable,
  which is the original risk); the tray schedules syncs itself (rejected: contradicts clarification C-Q3
  of 002, "the tray never syncs on its own", and needs the tray running); second FDA grant (rejected by
  the owner, Q1).

## R2. One-shot mode inside the tray

- **Decision**: a pure `launch_mode(args) -> LaunchMode { Menu, SyncOnce }` in `crates/wame-tray/src`
  (lib). `main()` checks it first. `SyncOnce`: locate `wame` with the existing `locate()`, run the
  existing Sync job (`wame sync`, stdin null, output captured and dropped), exit with the child's exit
  code (`1` if `wame` was not found). It builds no event loop, no tray icon, no menu, no window, and
  writes no files. `LSUIElement` (R5) prevents a Dock icon flash.
- **Rationale**: reuses `locate.rs` and `runner.rs`; the guarantee scan (`tests/guarantees.rs`) still
  applies to every source file.
- **Alternatives**: a second binary `wame-sync-once` (rejected: one more executable to sign and a third
  "product" in the bundle, for no gain).
- **Outcome visibility**: exit status only, as today's launch agent (whose output goes nowhere, bead
  wame-4kf.8). `wame status` shows freshness.

## R3. Per-person login item (Q3 = B)

- **Decision**: new `wame install --login-item`. From inside an app it writes
  `~/Library/LaunchAgents/dev.wame.tray.plist` (mode 0600 when new) with `Label = dev.wame.tray`,
  `ProgramArguments = ["/usr/bin/open", "-n", "-g", "<…/Wame.app>"]`, `RunAtLoad = true`,
  `LimitLoadToSessionType = Aqua`, `AssociatedBundleIdentifiers = ["dev.wame.tray"]`; then
  `launchctl bootout` (errors ignored) and `bootstrap gui/<uid>`, which starts the app now. Outside an
  app the option fails with exit 1 before any change: `--login-item needs wame to run from inside
  Wame.app`. It reuses `install.rs`'s plist writer and launchctl helpers.
- **Rationale**: same mechanism as the existing sync agent; `AssociatedBundleIdentifiers` (macOS 13+)
  makes System Settings → Login Items show "Wame"; `open -n` avoids the case where a running one-shot
  instance would swallow a plain `open`.
- **Alternatives**: `SMAppService` from the tray (rejected: needs new objc bindings and makes the tray
  manage system state); System Events login items via AppleScript (rejected: Automation prompt);
  system-wide `/Library/LaunchAgents` (rejected by the owner, Q3).

## R4. Detecting "running from inside an app" and the path written to configs

- **Decision**: `install` canonicalises `current_exe()` (`std::fs::canonicalize`) before using it, so a
  run through `/usr/local/bin/wame` writes the real bundle path. A pure function
  `app_bundle_of(exe: &Path) -> Option<PathBuf>` returns the `….app` ancestor when the path ends in
  `<name>.app/Contents/MacOS/<file>`.
- **Rationale**: on macOS `current_exe()` may return the symlink that was executed; configs must point at
  the stable bundle path. Pure function → unit tests.
- **Alternatives**: an environment variable set by the installer (rejected: fragile for later manual
  runs).

## R5. Bundle layout and Info.plist

- **Decision**: `Wame.app/Contents/{Info.plist, MacOS/wame-tray, MacOS/wame, Resources/uninstall.sh}`.
  Info.plist: `CFBundleIdentifier=dev.wame.tray`, `CFBundleName=Wame`, `CFBundleDisplayName=Wame`,
  `CFBundleExecutable=wame-tray`, `CFBundlePackageType=APPL`, `CFBundleShortVersionString` and
  `CFBundleVersion` = workspace version, `LSUIElement=true`, `LSMinimumSystemVersion=13.0`,
  `NSHumanReadableCopyright`. Template `packaging/Info.plist.in` with `@VERSION@`.
- **Rationale**: helper tools may live in `Contents/MacOS` (TN2206); the tray's sibling lookup expects it.

## R6. Universal binaries

- **Decision**: `cargo build --release --locked -p wame -p wame-tray --target aarch64-apple-darwin` and
  the same for `x86_64-apple-darwin`, then `lipo -create` per binary. Requires both rustup targets.
- **Rationale**: friends may have Intel Macs; `deny.toml` already targets both.

## R7. Signing

- **Decision**: `scripts/package.sh` reads `SIGN_IDENTITY` (default `wame Local Signing`; `-` = ad hoc;
  if the default identity is missing locally it falls back to ad hoc with a warning). Order: sign
  `Contents/MacOS/wame` with `--identifier dev.wame.cli`, then the app (`--identifier dev.wame.tray`).
  With `DEVELOPER_ID=1` it adds `--options runtime --timestamp`, and the pkg is signed with
  `INSTALLER_IDENTITY` via `productsign`, then `xcrun notarytool submit --wait --keychain-profile
  "$NOTARY_PROFILE"` and `xcrun stapler staple`.
- **Rationale**: TCC keys a grant to the code's designated requirement (identifier + certificate leaf);
  the same self-signed certificate everywhere keeps it stable across updates (SC-003). Ad hoc changes on
  every build.
- **Owner setup**: create a self-signed "Code Signing" certificate named `wame Local Signing` in
  Keychain Access → Certificate Assistant; export as `.p12`; `gh secret set MACOS_CERT_P12` (base64) and
  `MACOS_CERT_PASSWORD`.

## R8. Installer package

- **Decision**: stage `Applications/Wame.app` under a temp root; `pkgbuild --root <stage>
  --install-location / --identifier dev.wame.pkg --version <v> --scripts packaging/scripts
  --component-plist packaging/component.plist` where the component plist sets
  `BundleIsRelocatable = false`; then `productbuild --distribution packaging/distribution.xml --resources
  packaging/resources --package-path <dir> dist/Wame-<v>.pkg`, and copy to `dist/Wame.pkg`.
  `distribution.xml`: title "Wame", `welcome.html`, `conclusion.html`, `customize="never"`,
  `hostArchitectures="x86_64,arm64"`, `allowed-os-versions min="13.0"`, `enable_localSystem` only.
- **Rationale**: without `BundleIsRelocatable=false`, Installer "relocates" the install onto any other
  copy of a `dev.wame.tray` bundle (for example a dev build elsewhere).

## R9. Installer scripts

- **Decision**: POSIX `sh` scripts in `packaging/scripts/`:
  - `preinstall`: console user = `stat -f%Su /dev/console`; if a real user (not `root`, not
    `loginwindow`/empty): `launchctl bootout gui/<uid>/dev.wame.tray` (ignore errors) and
    `pkill -x wame-tray -U <uid>` (ignore errors).
  - `postinstall`: `mkdir -p /usr/local/bin`; if `/usr/local/bin/wame` exists and is not our link, log its
    target; `ln -sfn /Applications/Wame.app/Contents/MacOS/wame /usr/local/bin/wame`; for a real console
    user: `launchctl asuser <uid> sudo -u <user> -H env HOME=<home> PATH=<home>/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin <app>/Contents/MacOS/wame install --yes --launch-agent --login-item`;
    otherwise log "no console user; per-person setup skipped" and exit 0. A failing per-person step is
    logged and does not fail the install. All output goes to stdout/stderr, which Installer writes to
    `/var/log/install.log`.
  - Both honour `WAME_PKG_DRY_RUN=1` (print each command instead of running it) and
    `WAME_PKG_CONSOLE_USER` / `WAME_PKG_HOME` / `WAME_PKG_UID` overrides, used only by tests.
- **Rationale**: `launchctl asuser` puts the per-person `launchctl bootstrap gui/<uid>` calls inside the
  user's session; the dry-run hook makes the scripts testable (Principle IV) without root.

## R10. Uninstall

- **Decision**: `wame uninstall [--yes] [--purge]` in `crates/wame/src/cli/uninstall.rs`. Prints a
  plan, asks `Continue? [y/N]` unless `--yes`. Steps: remove `mcpServers.whatsapp` from the Claude
  Desktop config (backup + atomic write, reusing install's helpers; absent file or key = "nothing to
  do"); `claude mcp remove whatsapp` when `claude` is on PATH, else print it; for `dev.wame.sync` and
  `dev.wame.tray`: `launchctl bootout` (ignored errors) and delete the plist; `pkill -x wame-tray -U
  <uid>` equivalent through `/usr/bin/pkill`; with `--purge`, after taking the index lock like `purge`,
  remove the whole app data dir (refusing when it is a symlink). `WAME_TEST` skips launchctl/pkill as in
  install. `packaging/uninstall.sh` (copied to `Contents/Resources/uninstall.sh`): requires root; runs
  `wame uninstall --yes [--purge]` as the console user (like postinstall); removes `/usr/local/bin/wame`
  only if `readlink` points into `/Applications/Wame.app`; `rm -rf /Applications/Wame.app`;
  `pkgutil --forget dev.wame.pkg`.
- **Rationale**: per-person state is undone by the per-person tool; root-owned files by the root script.

## R11. CI and release

- **Decision**: `.github/workflows/ci.yml` (push, pull_request; `macos-15`): checkout, install stable
  toolchain + `cargo-deny` (pinned version), `scripts/gate.sh`, then `rustup toolchain install 1.89` and
  `cargo +1.89 build -p wame --locked`. `release.yml` (push tags `v*`; `macos-15`; `permissions:
  contents: write`): version check against `cargo metadata`, gate, both targets, import certificate into a
  temporary keychain (`security create-keychain`, `import`, `set-key-partition-list`, delete in an
  `always()` step), `scripts/package.sh`, `shasum -a 256 dist/*.pkg > dist/SHA256SUMS`, `gh release create
  "$GITHUB_REF_NAME" dist/Wame.pkg dist/Wame-<v>.pkg dist/SHA256SUMS --generate-notes`. Missing
  `MACOS_CERT_P12` → the job fails before publishing (FR-021). `pages.yml` (push to `master` with
  `site/**`, `workflow_dispatch`; `permissions: pages: write, id-token: write`):
  `actions/configure-pages`, `actions/upload-pages-artifact` (path `site`), `actions/deploy-pages`. Every
  `uses:` is pinned to a 40-hex commit with a version comment.
- **Rationale**: `gh` is preinstalled on GitHub runners, so publishing needs no extra action.

## R12. Website

- **Decision**: `site/index.html`, one file, inline `<style>` and a short inline `<script>`; serif stack
  `"Iowan Old Style", "Palatino Linotype", Palatino, Charter, Georgia, serif`; `max-width: 36rem`;
  headings `§ n` in `font-variant: small-caps`; tables with top/mid/bottom rules only;
  `prefers-color-scheme` dark palette; `@media print`. Language: every block carries `lang="en"` or
  `lang="es"`; CSS hides the non-selected language only when `html` has `data-lang` (set by the script
  from `localStorage`, else `navigator.language`), so without JS both show. Download button →
  `https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg`. Inline SVG of the tray glyph.
- **Check**: `crates/wame/tests/site.rs` reads `site/index.html` as text (no new dependency): every
  `data-pair` id appears once with `lang="en"` and once with `lang="es"`; the download URL is present; the
  seven tool names are present; no `src=` / `href=` / `url(` points at a host other than `github.com` and
  `yujikiriki.github.io` (plain links), and no `<script src`/`<link rel="stylesheet"`.

## R13. Tests for configuration files (FR-031) and workflows (FR-022)

- **Decision**: `crates/wame/tests/packaging_assets.rs` / `packaging_scripts.rs`: `plutil -lint` on every plist (skipped with a message if
  `plutil` is missing, which never happens on macOS); required Info.plist keys; `sh -n` on every script;
  dry-run runs of `preinstall`/`postinstall`/`uninstall.sh` with fake console users (real user, root,
  none) asserting the printed commands; welcome page contains the text `wame install` prints (run
  `wame install` with answer `n` under a temp `HOME`). `crates/wame/tests/workflow_{ci,release,pages}.rs`: text checks that
  every `uses:` is pinned to 40 hex, every job has `permissions`, `release.yml` triggers on `v*` tags,
  has the version check and does not publish without the certificate secret.
- **Rationale**: Principle IV needs a failing test per requirement; plain-text checks avoid a YAML
  dependency.
