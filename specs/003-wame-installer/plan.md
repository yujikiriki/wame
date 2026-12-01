# Implementation Plan: wame installer, release pipeline and download site

**Branch**: `spec/wame-installer` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/003-wame-installer/spec.md`

## Summary

Package the existing `wame` CLI and `wame-tray` menu-bar app as a signed, universal `Wame.app`, wrapped in
a `.pkg` that installs the app, links `wame` onto PATH, and runs the per-person setup (`wame install --yes
--launch-agent --login-item`). Two small code changes make one Full Disk Access grant cover everything and
make the login item per person: `wame install` learns a login-item option and, from inside an app, writes
its scheduled sync as "open Wame in one-shot sync mode"; `wame-tray` learns that one-shot mode. A new `wame
uninstall` reverses the per-person setup, and a root script removes the rest. GitHub Actions run the gate
on every push/PR, publish a release on `v*` tags, and publish a single self-contained bilingual page to
GitHub Pages. Research: [research.md](research.md).

## Technical Context

**Language/Version**: Rust (edition 2024): `crates/wame` minimum 1.89, `crates/wame-tray` minimum 1.92;
POSIX `sh` for installer scripts, `bash` for `scripts/package.sh`; HTML/CSS/JS (no build step) for the
site; GitHub Actions YAML.

**Primary Dependencies**: no new crates. Reused: `clap`, `serde_json`, `plist`, `anyhow` (wame);
`tray-icon`, `tao` (tray, untouched for the one-shot path). macOS tools: `pkgbuild`, `productbuild`,
`productsign`, `codesign`, `lipo`, `plutil`, `xcrun notarytool`/`stapler` (optional), `launchctl`,
`pkill`, `security`. GitHub: `gh` (preinstalled on runners), `actions/checkout`,
`actions/configure-pages`, `actions/upload-pages-artifact`, `actions/deploy-pages`, pinned by SHA.

**Storage**: files only: `~/Library/LaunchAgents/dev.wame.{sync,tray}.plist` (0600 when new), Claude
Desktop config (existing), app data dir (existing, 0700/0600). No new data formats.

**Testing**: `cargo test --workspace`. New in `crates/wame/tests`: `cli_install_login.rs`,
`cli_install_upgrade.rs`, `cli_uninstall.rs`, `packaging_assets.rs`, `packaging_scripts.rs`,
`package_script.rs`, `site.rs`, `workflow_{ci,release,pages}.rs`, `docs_readme.rs`,
`repo_files_helpers.rs` (+ `support/repo_files.rs`); in `crates/wame-tray/tests`: `sync_once.rs`. Owner-run end-to-end in [quickstart.md](quickstart.md).

**Target Platform**: macOS 13+ on Apple Silicon and Intel; GitHub-hosted `macos-15` runners; GitHub Pages.

**Project Type**: CLI + menu-bar desktop app + packaging/release tooling + static page.

**Performance Goals**: release published < 30 min after the tag (SC-005); page is one file, no external
requests (SC-006).

**Constraints**: constitution 1.1.0 (below); no new Rust dependencies; tests never touch the real
`~/Library` (temp `HOME`, `WAME_TEST`, `WAME_PKG_DRY_RUN`); no network in the binaries.

**Scale/Scope**: owner + a few friends; one app, one package, three workflows, one page.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle | Check | Result |
|---|---|---|
| I. Simplicity | Shell scripts + existing tools, no xtask crate, no new dependencies, no new abstraction; pure helpers (`app_bundle_of`, `launch_mode`) only where tests need them. | PASS |
| II. Local-only, read-only | Binaries gain no network code; CI now enforces the cargo-deny ban (fulfils "CI MUST enforce"); nothing opens WhatsApp's files except the existing snapshot path; new plists are 0600; `--purge` deletes only wame's own data dir and refuses a symlink. | PASS |
| III. Untrusted message text | No new message-handling surface; the one-shot mode drops `wame sync` output. | PASS (n/a) |
| IV. Tests prove behaviour | Every FR maps to a test (table below); synthetic data only; installer scripts testable through dry-run. | PASS |
| V. Structure | New code stays in `cli` (`uninstall.rs`, install changes) and in the tray crate; the tray still depends on nothing from `wame`, runs only `wame sync` in the new mode (already allowed), writes no files, opens no window. `packaging/`, `site/`, `.github/` are not crates. Tray contract document gains a "Launch modes" section. | PASS |

Post-design re-check (after Phase 1): PASS. No Complexity Tracking entries.

### FR → test map

| FR | Test (task) |
|---|---|
| FR-001, FR-002, FR-004, FR-023 | `package_script.rs`: staged layout, Info.plist version, signatures, inner identifier (T008) |
| FR-003 | `workflow_release.rs`: `lipo -archs` check step (T010) |
| FR-005 | `package_script.rs`: payload has the app and nothing under `Library` (T008) |
| FR-006–008, FR-011, FR-012, FR-016 | `packaging_scripts.rs`: dry runs of preinstall/postinstall/uninstall.sh (T007) |
| FR-008a | `cli_install_login.rs` (T003, absorbing T005) |
| FR-009, FR-031 | `packaging_assets.rs` (T006) |
| FR-010 | `cli_install_agent.rs` (T003); `sync_once.rs`, `guarantees.rs` (T004) |
| FR-013–015, FR-017 | `cli_uninstall.rs`, `cli_help.rs` (T014) |
| FR-018 | `workflow_ci.rs` (T019) |
| FR-019–022 | `workflow_release.rs` (T010) |
| FR-024–028 | `site.rs` (T016) |
| FR-029 | `workflow_pages.rs` (T017) |
| FR-030 | `docs_readme.rs` (T020) |
| SC-003 (upgrade) | `cli_install_upgrade.rs` (T012) |

## Project Structure

### Documentation (this feature)

```text
specs/003-wame-installer/
├── plan.md              # this file
├── research.md          # R1–R13
├── data-model.md        # artefacts and files the installer manages
├── quickstart.md        # validation guide (automated + owner-run)
├── contracts/
│   ├── cli-install-uninstall.md   # install --login-item, in-app launch agent, uninstall
│   ├── tray-launch-modes.md       # --sync-once (amends 002 tray-cli.md)
│   ├── package.md                 # bundle layout, pkg, scripts, dry-run interface
│   ├── release-pipeline.md        # ci/release/pages workflows, secrets, outputs
│   └── site.md                    # page structure and checks
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
crates/wame/src/cli/
├── install.rs          # + --login-item, canonical exe, in-app launch agent, shared helpers pub(crate)
├── uninstall.rs        # new: wame uninstall
└── mod.rs              # + Uninstall subcommand, Install.login_item
crates/wame/tests/
├── support/repo_files.rs  # new shared helper
├── cli_install_agent.rs   # extended
├── cli_install_login.rs, cli_install_upgrade.rs, cli_uninstall.rs, cli_help.rs
├── packaging_assets.rs, packaging_scripts.rs, package_script.rs
├── site.rs, docs_readme.rs, repo_files_helpers.rs
└── workflow_ci.rs, workflow_release.rs, workflow_pages.rs
crates/wame-tray/src/
├── launch.rs           # new: LaunchMode, launch_mode(), sync_once()
├── lib.rs              # + mod launch
└── main.rs             # + SyncOnce dispatch before the event loop
crates/wame-tray/tests/sync_once.rs
packaging/
├── Info.plist.in
├── component.plist
├── distribution.xml
├── resources/{welcome.html, conclusion.html}
├── scripts/{preinstall, postinstall}
└── uninstall.sh
scripts/package.sh       # build, lipo, stage, sign, pkg, optional notarize; --stage-only for tests
site/index.html
.github/workflows/{ci.yml, release.yml, pages.yml}
specs/001-whatsapp-mcp-server/contracts/cli.md   # + uninstall, install --login-item
specs/002-wame-tray/contracts/tray-cli.md        # + launch modes
README.md                                        # + Install with the .pkg, Uninstall, Releases, signing setup
.gitignore                                       # + dist/
```

**Structure Decision**: the existing two-crate workspace is unchanged; packaging, site and workflows are
plain files at the repository root, next to `scripts/`.

## Complexity Tracking

No violations.
