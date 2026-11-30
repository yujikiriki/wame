# Contract: app bundle, package, installer scripts, packaging script

## `scripts/package.sh`

```
scripts/package.sh [--stage-only] [--host-only] [--prebuilt <dir>]
```

| Env | Default | Meaning |
|---|---|---|
| `SIGN_IDENTITY` | `wame Local Signing` | codesign identity; `-` = ad hoc; default missing locally → ad hoc + warning |
| `DEVELOPER_ID` | unset | `1` → `--options runtime --timestamp`, then `productsign` + notarize |
| `INSTALLER_IDENTITY` | unset | productsign identity (with `DEVELOPER_ID=1`) |
| `NOTARY_PROFILE` | unset | `notarytool` keychain profile (with `DEVELOPER_ID=1`) |
| `WAME_PACKAGING_DIR` | `packaging` | where the plist templates, distribution, resources and scripts are read from (tests point it at fixtures) |
| `WAME_DIST_DIR` | `dist` | output folder (tests use a temp dir) |

Steps: read the workspace version (`cargo metadata`); build `wame` and `wame-tray` release for
`aarch64-apple-darwin` and `x86_64-apple-darwin` (`--host-only`: host target only, no lipo); `lipo
-create`; stage `dist/stage/Applications/Wame.app` (layout below, Info.plist from `packaging/Info.plist.in`
with `@VERSION@` replaced, `uninstall.sh` copied to `Resources/`, mode 0755); sign inner `wame`
(`--identifier dev.wame.cli`), then the app; `--stage-only` stops here. Then `pkgbuild` (identifier
`dev.wame.pkg`, version, `--install-location /`, `--scripts packaging/scripts`, `--component-plist
packaging/component.plist`), `productbuild --distribution packaging/distribution.xml --resources
packaging/resources`, output `dist/Wame-<v>.pkg` and a copy `dist/Wame.pkg`. Exit non-zero on any failure.
Works unchanged on the owner's Mac and in CI.

## Bundle layout

```
Wame.app/Contents/Info.plist
Wame.app/Contents/MacOS/wame-tray
Wame.app/Contents/MacOS/wame
Wame.app/Contents/Resources/uninstall.sh
```

Info.plist keys: see [data-model.md](../data-model.md).

## Package

- Payload: `/Applications/Wame.app` only; `BundleIsRelocatable = false`.
- `distribution.xml`: title Wame, `welcome.html`, `conclusion.html`, `customize="never"`,
  `hostArchitectures="x86_64,arm64"`, minimum macOS 13.0, local system domain only.
- `welcome.html`: contains the exact notice text `wame install` prints, and says what the installer will
  set up (app, `wame` on PATH, Claude Desktop/Code, background sync, login item).
- `conclusion.html`: (1) System Settings → Privacy & Security → Full Disk Access → turn on **Wame**;
  (2) restart Claude Desktop; (3) "Run doctor" in the menu checks everything; (4) Claude Code users:
  `claude mcp list` should show `whatsapp`, else run `wame install --claude-code --yes`.

## Installer scripts (`packaging/scripts/preinstall`, `postinstall`) and `packaging/uninstall.sh`

POSIX `sh`, `set -u`. Console user = `stat -f%Su /dev/console`; a *real user* is non-empty and not
`root`/`loginwindow`. Test overrides (only these): `WAME_PKG_CONSOLE_USER`, `WAME_PKG_UID`,
`WAME_PKG_HOME`, `WAME_PKG_ROOT` (prefix for `/Applications` and `/usr/local/bin`),
`WAME_PKG_ASSUME_ROOT=1` (treat the caller as root, for `uninstall.sh` tests), `WAME_PKG_USER_SHELL`
(login shell used for the `claude` lookup instead of `dscl`), and
`WAME_PKG_DRY_RUN=1` → print each external command as `+ <cmd> <args>` instead of running it.

| Script | Real user | No real user |
|---|---|---|
| `preinstall` | `launchctl bootout gui/<uid>/dev.wame.tray` (ignored), `pkill -x wame-tray -U <uid>` (ignored); exit 0 | log `no console user`; exit 0 |
| `postinstall` | `mkdir -p <root>/usr/local/bin`; log a replaced non-matching target; `ln -sfn <root>/Applications/Wame.app/Contents/MacOS/wame <root>/usr/local/bin/wame`; resolve `claude` as the user with `sudo -u <user> -H <login shell> -lc 'command -v claude'` (login shell from `dscl . -read /Users/<user> UserShell`; empty result ignored) and prepend its folder to PATH; `launchctl asuser <uid> sudo -u <user> -H env HOME=<home> PATH=[<claude dir>:]<home>/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin <app>/Contents/MacOS/wame install --yes --launch-agent --login-item`; a failure of that step is logged, exit stays 0 | link created; log `no console user; per-person setup skipped`; exit 0 |
| `uninstall.sh [--purge]` | must be root (else exit 1 with a message); `… wame uninstall --yes [--purge]` as the user (same form as postinstall); remove the link only if `readlink` points into `<root>/Applications/Wame.app`; `rm -rf <root>/Applications/Wame.app`; `pkgutil --forget dev.wame.pkg` (ignored if unknown) | same minus the per-person step |
