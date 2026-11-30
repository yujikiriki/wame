# wame installer: a macOS `.pkg` for Wame.app (tray + `wame` CLI), released by GitHub Actions, with a download site

## Context
wame (the WhatsApp MCP server/CLI) and wame-tray (the menu-bar app) work, but they only run from
`target/release` in a terminal that has Full Disk Access. The owner wants one double-click installer for
themselves and a few friends, so nobody needs Rust, a terminal or manual setup. This also covers the open
follow-ups wame-r2j (`.app` bundle with a stable FDA grant) and wame-575 (start at login).

Owner decisions (2026-11-30):
- **Audience:** the owner and a few people. No public release yet.
- **Format:** a `.pkg` installer.
- **Installing does all of this:** puts the tray in `/Applications` and starts it at login; registers with
  Claude Desktop and Claude Code; installs background auto-sync (the `dev.wame.sync` launch agent); puts
  `wame` on PATH.
- **Signing:** a self-signed local code-signing certificate, so the FDA grant survives updates. The script
  switches to Developer ID signing plus notarization when environment variables are set.
- **Process:** speckit-autopilot, then cursor-agent delegates on `grok-4.7-high`. **Every delegate must use
  the mandatory tools** from AGENTS.md.
- **Release:** GitHub Actions builds, signs and publishes the `.pkg` as a GitHub Release when a version tag
  (`v*`) is pushed. Every push and every PR runs the test gate.
- **Website:** one self-contained, minimal, academic-style HTML page on GitHub Pages
  (`https://yujikiriki.github.io/wame/`), in English and Spanish with a language switch. It has two parts:
  - Part I, for friends, family and fools: plain language.
  - Part II, technical.

  The repo `yujikiriki/wame` is public, so Releases and Pages cost nothing.

Facts from exploration that the design relies on:
- The tray already expects to sit next to `wame` in `Foo.app/Contents/MacOS/`.
  - `crates/wame-tray/src/locate.rs:20-51` looks in order for `WAME_BIN`, then the sibling `wame`, then `PATH`.
  - Its tests already use `/Applications/Wame.app/Contents/MacOS/...`.
  - The Dock icon is hidden through `ActivationPolicy::Accessory` (`main.rs:61`). The menu-bar icon is drawn in
    code, so there is no asset file.
- `wame install` (`crates/wame/src/cli/install.rs`) writes `current_exe()` (:122) into every config: Claude
  Desktop `mcpServers.whatsapp` (:277), `claude mcp add` (:308), and the plist written by `--launch-agent`
  (:389, `StartInterval=900`).
  - Run from the bundle, every config points to `/Applications/Wame.app/Contents/MacOS/wame`, a stable path.
  - `--yes` skips the prompt (:89-97).
  - It reads `HOME`, `getuid()` and `PATH` from the environment, so a root postinstall must run it as the
    logged-in user.
- No uninstall exists. `purge` only deletes the index, snapshots and audit log.
- No packaging exists anywhere (no Info.plist, pkgbuild or CI). The only script is `scripts/gate.sh`.
- Constitution v1.1.0:
  - Packaging files are not a crate, so no amendment is expected.
  - The tray's rules ("only 5 wame commands", "writes no files", "no network") stay untouched because the
    tray code does not change.
  - Principle IV: every requirement needs an automated test.
- This Mac has **no code-signing identity yet**. `pkgbuild`, `productbuild`, `codesign` and `hdiutil` are
  present. Only the `aarch64-apple-darwin` Rust target is installed.

## Execution
0. **In this session, before autopilot: get the mandatory tools ready** (this is bead wame-c76).
   - `zg` is installed but has no index for this repo. Build that index.
   - Re-index codebase-memory for the current `crates/` layout.
   - Fix AGENTS.md: the binary is `zg`, and context7 is reached through `npx ctx7@latest` because the
     context7 MCP is blocked in Cursor.
   - Update the `wame-cursor-probe-2026-11-28` bd memory, which says zg is missing.
   - Delegate prompts must require a **"Tools used" section** in every DONE report: which codebase-memory,
     Serena, zg, rg, rtk and ctx7 calls were made and why. The Sonnet review rejects a report without
     it, or one that falls back to plain grep, find or cat when a mandatory tool applies.
1. Copy this plan to `specs/input/wame-installer.md` and run **speckit-autopilot** with it as the feature
   description. That runs specify, clarify, plan, tasks and analyze on feature `003-wame-installer`.
   - Critical and high questions go to the owner, who is present this time.
   - Every analyze finding gets fixed.
2. Autopilot delegates the tasks through **delegate-external-agents** to cursor-agent with
   `CURSOR_MODEL=grok-4.7-high`, on the usual beads epic, worktrees, Sonnet review and merge to the epic
   branch.
   - Nothing reaches master or origin without the owner.
3. These steps need the owner's go-ahead:
   - merging to master and pushing;
   - setting the signing secrets and turning on Pages;
   - pushing the first `v0.1.0` tag, which publishes the release.
4. When the epic closes, close wame-r2j and wame-575 as covered. wame-3vu (`launchctl kickstart`) stays
   separate.

## What gets built

### A. The bundle: `Wame.app`
- `Contents/Info.plist` from a template, with the version filled in from the workspace `Cargo.toml` (0.1.0).
  - `CFBundleIdentifier=dev.wame.tray`, `CFBundleExecutable=wame-tray`, `CFBundleName=Wame`.
  - `LSUIElement=true`, which backs up the existing Accessory policy.
  - `LSMinimumSystemVersion=13.0`.
- `Contents/MacOS/wame-tray` and `Contents/MacOS/wame` are **universal** binaries (arm64 and x86_64 joined
  with `lipo`, since friends may have Intel Macs). `deny.toml` already targets both.
  - The build needs `rustup target add x86_64-apple-darwin`.
- Signing, inside first:
  - Sign `wame` with identifier `dev.wame.cli`, then the app as `dev.wame.tray`.
  - `SIGN_IDENTITY` defaults to "wame Local Signing"; `-` means ad hoc.
  - When `INSTALLER_IDENTITY` and `NOTARY_PROFILE` are set, the script adds hardened runtime and `--timestamp`,
    runs `productsign`, `xcrun notarytool submit --wait` and `stapler`.
- No app icon in v1; Finder shows the generic one.

### B. The package: `dist/Wame-<version>.pkg`
The pkg identifier is `dev.wame.pkg`; it is built with `pkgbuild` and then `productbuild --distribution`.
- **Payload**
  - `/Applications/Wame.app`
  - `/Library/LaunchAgents/dev.wame.tray.plist`: the login item.
    - `ProgramArguments=[/usr/bin/open, /Applications/Wame.app]`. Launching through LaunchServices makes
      Wame.app the process macOS holds responsible for Full Disk Access.
    - `RunAtLoad=true`, `LimitLoadToSessionType=Aqua`, `AssociatedBundleIdentifiers=dev.wame.tray`. The last
      key makes it show as "Wame" under System Settings → Login Items.
- **preinstall** (for upgrades): boot out the tray agent for the console user and quit any running `wame-tray`.
- **postinstall** (runs as root, logs to `/var/log/install.log`):
  1. `mkdir -p /usr/local/bin`, then `ln -sf /Applications/Wame.app/Contents/MacOS/wame /usr/local/bin/wame`.
  2. Find the console user with `stat -f%Su /dev/console`. When nobody is logged in, or the user is root,
     skip the per-user steps and log that they were skipped.
  3. As that user, run `launchctl asuser <uid> sudo -u <user> env HOME=<home> PATH=<home>/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin /Applications/Wame.app/Contents/MacOS/wame install --yes --launch-agent`.
     This configures Claude Desktop and Claude Code, writes config.toml and installs `dev.wame.sync`. All of
     it already exists in `install.rs`.
  4. `launchctl bootout` and then `bootstrap gui/<uid> /Library/LaunchAgents/dev.wame.tray.plist`, so the tray
     starts now.
- **Installer pages**
  - **Welcome/ReadMe:** shows the same privacy notice `wame install` prints, so the user's consent to `--yes`
    is informed. One source of truth: a test fails when the ReadMe and install.rs `NOTICE` differ.
  - **Conclusion:** two things to do:
    1. Turn on **Wame** under System Settings → Privacy & Security → Full Disk Access.
    2. Restart Claude Desktop.

    It also says that the tray's "Run doctor" checks the setup.
- **Friends' first run:** a downloaded pkg without a Developer ID signature is blocked once. They allow it
  with System Settings → Privacy & Security → "Open Anyway". This is documented on the README install
  section.

### C. Uninstall
- New **`wame uninstall [--yes] [--purge]`** in `crates/wame/src/cli/uninstall.rs`, the reverse of install.
  It reuses `desktop_path`, `follow_config_file`, `unique_backup_path`, `atomic_write`, `find_on_path`,
  `launch_agent_path` and the launchctl helpers from `install.rs`. Move the shared ones to `pub(crate)`.
  - Remove `mcpServers.whatsapp` from the Claude Desktop config, after a backup and with an atomic write.
  - Run `claude mcp remove whatsapp`, or print that command when `claude` is not on PATH.
  - Boot out and delete `dev.wame.sync.plist`.
  - `--purge` also runs the existing purge logic.
  - It keeps `config.toml` and prints what it kept.
  - Tests mirror the install tests: a temp `HOME` and `WAME_TEST` set, so they never touch real paths.
- `Wame.app/Contents/Resources/uninstall.sh`, which the user runs with `sudo`:
  1. Run `wame uninstall --yes` as the console user.
  2. Boot out and remove `/Library/LaunchAgents/dev.wame.tray.plist`.
  3. Remove the `/usr/local/bin/wame` symlink, but only if it points into Wame.app.
  4. Remove `/Applications/Wame.app`.
  5. Run `pkgutil --forget dev.wame.pkg`.

### D. GitHub Actions: CI and releases
All third-party actions are pinned by commit SHA. Each job gets the smallest `permissions` it needs.
- **`.github/workflows/ci.yml`**, on every push and PR, on a `macos-14` runner:
  - Install stable Rust and `cargo-deny`, then run `scripts/gate.sh`. This also meets the constitution's
    "CI MUST enforce the [network crate] ban", which has had no CI until now.
  - An extra step, `cargo +1.89 build -p wame`, closes the rust-version check that T022 had to skip
    locally.
- **`.github/workflows/release.yml`**, on a pushed tag `v*`:
  1. Fail if the tag and the workspace `Cargo.toml` version differ.
  2. Run the gate.
  3. `rustup target add x86_64-apple-darwin aarch64-apple-darwin`.
  4. Import the signing certificate into a temporary keychain that is deleted at the end of the job. The
     certificate comes from the secrets `MACOS_CERT_P12` (base64) and `MACOS_CERT_PASSWORD`.
     - CI and local builds use the **same** self-signed certificate, so the Full Disk Access grant stays
       valid across every release.
  5. Run `scripts/package.sh`.
  6. Write `SHA256SUMS`.
  7. Run `gh release create "$TAG" dist/Wame.pkg dist/Wame-<version>.pkg SHA256SUMS --generate-notes`.
     `gh` comes preinstalled on the runner, so no extra action is needed.
     - The fixed asset name `Wame.pkg` makes
       `https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg` always point to the newest
       release. The website links there.
  - When the optional secrets `DEVELOPER_ID_APP`, `DEVELOPER_ID_INSTALLER` and `NOTARY_*` exist, the same
    workflow signs with Developer ID and notarizes. That is the path to a public release later.
- **`.github/workflows/pages.yml`**, on a push to master that changes `site/**` and on manual dispatch:
  - `actions/upload-pages-artifact` with `site/`, then `actions/deploy-pages`.
  - Pages source is "GitHub Actions". The existing `docs/` folder is **not** published, so the spec
    markdown stays out of the site.

### E. The website: `site/index.html`
- **Self-contained:** one file with inline CSS and a few lines of inline JS.
  - No external fonts, scripts, images or analytics.
  - The menu-bar glyph is an inline SVG.
- **Style:** minimal academic, matching the owner's document style.
  - System serif stack (Iowan Old Style, Palatino, Charter, Georgia) with a narrow column of about 36rem.
  - § numbered headings in small caps; booktabs-style tables with only top, middle and bottom rules.
  - Margin notes collapse inline on phones.
  - Light and dark through `prefers-color-scheme`.
  - Printable.
- **Bilingual:** every content block exists as `lang="en"` and `lang="es"`.
  - A small "EN · ES" switch toggles `html[data-lang]`.
  - The first default comes from `navigator.language`, and the last choice is remembered in `localStorage`.
  - Without JS both languages show, one under the other.
- **Part I — For friends, family and fools / Para amigos, familia y despistados.** The Spanish wording gets
  settled in clarify.
  - What wame does, in one paragraph: Claude can read and search your WhatsApp history on your Mac.
  - What you need: a Mac, WhatsApp Desktop, Claude Desktop.
  - A big download button pointing to the latest `Wame.pkg`.
  - Installing in 4 steps, with the "Open Anyway" step and the Full Disk Access step explained in plain
    words.
  - Five example questions to ask Claude.
  - What stays private, said plainly: nothing leaves the Mac except what Claude reads for your question,
    and you can exclude chats.
  - How to uninstall.
- **Part II — Technical notes / Notas técnicas.**
  - Architecture: a read-only snapshot of `ChatStorage.sqlite`, an SQLite FTS index, and an MCP server
    over stdio.
  - A table of the 7 MCP tools.
  - A table of the CLI commands.
  - Config and scope (`config.toml`).
  - The guarantees: never touches WhatsApp's own files, no network code (cargo-deny ban), 0600/0700 file
    modes, an audit log without message text.
  - What the installer changes on the Mac: file paths, the two launch agents, the Claude configs.
  - How to verify a download: `shasum -a 256`, `pkgutil --check-signature`, `codesign -dv`.
  - Build from source.
  - The release pipeline.
  - A link to the repo.
- **Facts come from the README and the contracts.** A test in the gate checks that:
  - every `lang="en"` block has an `es` sibling;
  - the download link is the `releases/latest/download/Wame.pkg` URL;
  - the tool list matches the 7 MCP tool names;
  - the file loads nothing external (no `src`/`href` to another host, other than links to github.com).
- The repo's homepage URL gets set to the Pages URL.

### F. Files (indicative; spec-kit's plan finalises them)
- `.github/workflows/{ci,release,pages}.yml`, `site/index.html`, `crates/wame/tests/site.rs`.
- `packaging/Info.plist.in`, `packaging/dev.wame.tray.plist`, `packaging/scripts/{preinstall,postinstall}`,
  `packaging/distribution.xml`, `packaging/resources/{welcome,conclusion}.html`, `packaging/uninstall.sh`.
- `scripts/package.sh` builds, lipo-joins, assembles, signs, builds the pkg and optionally notarizes.
  `dist/` goes into `.gitignore`.
- `crates/wame/src/cli/{uninstall.rs,mod.rs,install.rs}`.
- Tests:
  - `crates/wame/tests/cli_uninstall.rs`.
  - `crates/wame/tests/packaging.rs`: `plutil -lint` the plists, `sh -n` the scripts, check the required
    Info.plist and launch-agent keys, and check that the notice in the ReadMe matches `NOTICE`.
- Docs:
  - `specs/001-whatsapp-mcp-server/contracts/cli.md`: add `uninstall`.
  - README: new "Install with the .pkg" and "Uninstall" sections, which replace the "launch from a terminal"
    advice for the tray.
  - A short how-to for creating the self-signed certificate.

## Known risk to verify early
The sync launch agent (`dev.wame.sync`) runs the nested `wame` directly from launchd. macOS may hold that
binary responsible for Full Disk Access instead of Wame.app.
- **Check:** after one FDA grant to Wame, `wame status` shows a fresh sync within 15 minutes.
- **If it doesn't:**
  - Point the plist at the app, or
  - document a second grant for `/Applications/Wame.app/Contents/MacOS/wame` (in the FDA pane: + then
    ⌘⇧G).

  Decide which in clarify or after the first install on the owner's Mac.

## Verification
1. `scripts/gate.sh`: fmt, clippy, tests (including the new uninstall and packaging tests) and cargo-deny.
2. `scripts/package.sh` produces `dist/Wame-0.1.0.pkg`. Then:
   - `pkgutil --payload-files` lists the app and the plist.
   - `codesign --verify --deep --strict -v dist/.../Wame.app` passes.
   - `lipo -archs` prints `x86_64 arm64` for both binaries.
3. **Owner, once:**
   1. Create the "wame Local Signing" certificate in Keychain Access → Certificate Assistant (type Code
      Signing). `security find-identity -v -p codesigning` then shows 1 identity.
   2. Export it as a `.p12` and set the secrets:
      `base64 -i wame.p12 | gh secret set MACOS_CERT_P12` and `gh secret set MACOS_CERT_PASSWORD`.
   3. Turn on Pages with the source "GitHub Actions":
      `gh api -X POST repos/yujikiriki/wame/pages -f build_type=workflow`.
4. **CI:**
   - A push and a PR run `ci.yml` green.
   - Pushing tag `v0.1.0` creates a release with `Wame.pkg`, `Wame-0.1.0.pkg` and `SHA256SUMS`.
   - `codesign -dr -` on the CI-built app shows the same certificate leaf as a local build.
5. **Website:**
   - `https://yujikiriki.github.io/wame/` loads with the network tab showing only the page itself.
   - EN/ES switches; Part I and Part II read well on a phone and in dark mode.
   - The download button fetches the latest `Wame.pkg`.
6. **Owner, on their own Mac,** with the pkg downloaded from the release:
   1. Install the pkg. The tray appears and `which wame` gives `/usr/local/bin/wame`.
   2. Grant FDA to Wame. "Run doctor" says all ok.
   3. Restart Claude Desktop: the seven tools are there.
   4. Reboot: the tray comes back.
   5. Within 15 minutes `wame status` shows a new sync time. This tests the risk above.
7. **Update test:** bump the version, tag `v0.1.1`, install the new release. The FDA grant still works without granting again,
   which proves the self-signed identity is stable.
8. **Friend path:** follow Part I of the website on a second Mac or a second user account. The "Open Anyway" flow and the
   install both work.
9. **Uninstall:**
   - Run `sudo /Applications/Wame.app/Contents/Resources/uninstall.sh`.
   - The app, both agents and the symlink are gone, and the Claude Desktop config has no `whatsapp` entry.
     A backup file is present.
   - `claude mcp list` no longer shows whatsapp.
