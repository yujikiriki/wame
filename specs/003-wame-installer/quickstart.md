# Quickstart: validating the wame installer

Contracts: [cli-install-uninstall](contracts/cli-install-uninstall.md),
[tray-launch-modes](contracts/tray-launch-modes.md), [package](contracts/package.md),
[release-pipeline](contracts/release-pipeline.md), [site](contracts/site.md).

## Prerequisites

- macOS 13+; Rust stable (≥ 1.92) and `cargo-deny`; Xcode command line tools (`pkgbuild`, `codesign`,
  `lipo`, `plutil`).
- For a universal build: `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.
- Steps marked **owner** touch the real Mac (Applications, LaunchAgents, Claude config, Full Disk Access)
  or GitHub settings; automated checks never do.

## 1. Gate (every change)

```bash
scripts/gate.sh
```

Includes the new `cli_uninstall`, `cli_install_login`, extended `cli_install_agent`, `packaging`, `site`,
`workflows` tests and the tray's `launch_mode` / one-shot tests.

## 2. Stage the app (no root, no install)

```bash
SIGN_IDENTITY=- scripts/package.sh --stage-only --host-only
codesign --verify --strict --verbose=2 dist/stage/Applications/Wame.app
codesign -dv dist/stage/Applications/Wame.app/Contents/MacOS/wame 2>&1 | grep 'Identifier=dev.wame.cli'
plutil -p dist/stage/Applications/Wame.app/Contents/Info.plist
```

Expect: verification passes, layout as in [package.md](contracts/package.md), `LSUIElement => true`.

## 3. Build the package

```bash
scripts/package.sh                 # universal; signs with "wame" or ad hoc + warning
pkgutil --payload-files dist/Wame.pkg | grep 'Applications/Wame.app/Contents/MacOS/wame'
lipo -archs dist/stage/Applications/Wame.app/Contents/MacOS/wame   # x86_64 arm64
```

## 4. Installer script dry runs (no root)

```bash
WAME_PKG_DRY_RUN=1 WAME_PKG_CONSOLE_USER=alice WAME_PKG_UID=501 WAME_PKG_HOME=/Users/alice \
  WAME_PKG_ROOT="$(mktemp -d)" sh packaging/scripts/postinstall
WAME_PKG_DRY_RUN=1 WAME_PKG_CONSOLE_USER=root sh packaging/scripts/postinstall   # "per-person setup skipped"
```

## 5. Owner: one-time signing setup

1. Keychain Access → Certificate Assistant (app menu, not File; or open
   `/System/Library/CoreServices/Certificate Assistant.app`) → Create a Certificate: name `wame`,
   Identity Type Self Signed Root, Certificate Type Code Signing. In My Certificates, set Trust →
   Code Signing: Always Trust. Then `security find-identity -v -p codesigning` lists `"wame"`.
2. First local `scripts/package.sh`: allow `codesign` to use the `wame` key (Always Allow); an
   unanswered prompt fails with `errSecInternalComponent`.
3. Export `wame` from My Certificates (so the private key is included) as `wame.p12` with a
   password; `base64 -i wame.p12 | gh secret set MACOS_CERT_P12`; `gh secret set MACOS_CERT_PASSWORD`;
   then delete `wame.p12`. Full steps: README "Releases".
4. `gh api -X POST repos/yujikiriki/wame/pages -f build_type=workflow` (Pages source: GitHub Actions).

## 6. Owner: install on the Mac (SC-001, SC-002)

1. Open `dist/Wame.pkg` (or the release download), click through. The welcome page shows the notice.
2. Menu-bar icon appears; no Dock icon. `which wame` → `/usr/local/bin/wame`;
   `wame config --path` prints the config path.
3. System Settings → Privacy & Security → Full Disk Access → turn on **Wame**. Menu → "Run doctor": all ok.
4. Restart Claude Desktop: seven wame tools listed. `claude mcp list` shows `whatsapp`.
5. System Settings → General → Login Items shows **Wame**. Log out and in: the icon comes back.
6. Wait ≤ 15 minutes without using the menu: `wame status` shows a newer last sync (background sync
   through the app, FR-010). `launchctl print gui/$UID/dev.wame.sync` shows the `open -n -g … --sync-once`
   arguments.

## 7. Owner: CI, release, site (SC-005, SC-006, SC-008)

1. Push a branch: `ci` runs green.
2. `git tag v0.1.0 && git push origin v0.1.0`: release `v0.1.0` with `Wame.pkg`, `Wame-0.1.0.pkg`,
   `SHA256SUMS`; `curl -sIL https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg` ends in
   200.
3. `codesign -dr - /Applications/Wame.app` after installing the CI build shows the same certificate leaf
   as a local build.
4. `https://yujikiriki.github.io/wame/`: the network panel shows only the page; EN/ES switch works and is
   remembered; Spanish browser → Spanish first; phone width, dark mode and print preview read well; the
   download button fetches `Wame.pkg`.

## 8. Owner: update (SC-003)

Bump the workspace version, tag `v0.1.1`, install the new release over the old one: the tray restarts on
the new version, no new Full Disk Access prompt, "Run doctor" all ok, `config.toml` unchanged.

## 9. Owner: friend path (SC-007)

On a second Mac or user account, follow only Part I of the page: download, Open Anyway, install, grant,
restart Claude Desktop, ask one of the example questions.

## 10. Owner: uninstall (SC-004)

```bash
sudo /Applications/Wame.app/Contents/Resources/uninstall.sh
```

The app, `/usr/local/bin/wame`, both plists in `~/Library/LaunchAgents` and the running tray are gone;
Claude Desktop config has no `whatsapp` entry and a `.bak-…` file exists; `claude mcp list` has no
`whatsapp`; `~/Library/Application Support/wame` is kept. With `--purge` that folder is gone too.
