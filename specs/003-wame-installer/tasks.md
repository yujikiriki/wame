---

description: "Task list for the wame installer, release pipeline and download site"
---

# Tasks: wame installer, release pipeline and download site

**Input**: Design documents from `specs/003-wame-installer/`

**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/ (cli-install-uninstall.md,
tray-launch-modes.md, package.md, release-pipeline.md, site.md), quickstart.md

**Tests**: Required (constitution IV). Every implementation task writes the tests for the requirements it
implements, in the files it names, and is done only when those tests pass and `scripts/gate.sh` passes.
Tests never touch the real `~/Library`, `/Applications` or `/usr/local/bin`: temp `HOME`, `WAME_TEST`,
`WAME_PKG_DRY_RUN=1` and `WAME_PKG_ROOT`. Synthetic data only. Tests that read repository files locate
the root as `env!("CARGO_MANIFEST_DIR")/../..`.

**Owner-run**: tasks marked **(owner-run)** need the real Mac, GitHub settings or secrets. No agent runs
them.

**Claude-run**: tasks marked **(claude-run)** need index/tool setup or bead operations, which delegates
may not do.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel: different files, no dependencies on incomplete tasks.
- **[Story]**: Which user story the task belongs to (US1–US6 in spec.md).

## Path Conventions

Cargo workspace: `crates/wame/` (CLI, tests in `crates/wame/tests/`) and `crates/wame-tray/`. New
root-level folders: `packaging/`, `site/`, `.github/workflows/`. Paths are relative to the repository
root. A task may edit only the files it lists.

---

## Phase 1: Setup

- [ ] T001 (claude-run) Make the mandatory tools usable in this repository (bead wame-c76): build the
  `zg` index, re-index codebase-memory for the `crates/` layout, and correct AGENTS.md (the binary is
  `zg`; context7 is reached with `npx ctx7@latest` inside Cursor). Files: `AGENTS.md`.
- [ ] T002 [P] Add a shared test helper for reading repository text files in
  `crates/wame/tests/support/repo_files.rs` and register it in `crates/wame/tests/support/mod.rs`:
  `repo_root()`, `read_repo_file(rel)`, `uses_lines(yaml) -> Vec<(line_no, action, ref)>`,
  `is_pinned_sha(ref)` (40 lowercase hex), `jobs_without_permissions(yaml)` (text-based, top-level `jobs:`
  children lacking a `permissions:` key at job level unless the workflow sets it at top level), and
  `external_refs(html) -> Vec<String>` (values of `src=`, `href=`, `url(` and `@import` that start with
  `http`). Tests: `crates/wame/tests/repo_files_helpers.rs` exercises each helper on inline strings. Files: `crates/wame/tests/support/repo_files.rs`, `crates/wame/tests/support/mod.rs`,
  `crates/wame/tests/repo_files_helpers.rs`.

---

## Phase 2: Foundational (one grant covers every sync)

**Purpose**: FR-010, the code both the installer (US1) and updates (US3) rely on.

- [ ] T003 Canonical executable path and in-app background sync in `crates/wame/src/cli/install.rs`, per
  contracts/cli-install-uninstall.md "Executable path" and step 5, and research R1/R4:
  - `current_exe()` returns the canonicalised path;
  - new pure `pub(crate) fn app_bundle_of(exe: &Path) -> Option<PathBuf>`;
  - `launch_agent_bytes` writes `ProgramArguments = ["/usr/bin/open", "-n", "-g", <app>, "--args",
    "--sync-once"]` when in an app, else `[<exe>, "sync"]` (data-model.md "Per-person files",
    `dev.wame.sync.plist`);
  - make the helpers that uninstall and the login item will reuse `pub(crate)`: `desktop_path`,
    `follow_config_file`, `unique_backup_path`, `atomic_write`, `unix_secs`, `find_on_path`,
    `launch_agent_path`, `load_launch_agent` (generalised to take a label), `current_uid`.
  Tests: extend `crates/wame/tests/cli_install_agent.rs` (dev build keeps `[exe, sync]`; a copy of the
  `wame` test binary placed at `<tmp>/Wame.app/Contents/MacOS/wame` writes the `open -n -g … --sync-once`
  arguments; install run through a symlink writes the canonical path) and add unit tests for
  `app_bundle_of` (`.app` match, no `.app`, `.app` not followed by `Contents/MacOS`). Files:
  `crates/wame/src/cli/install.rs`, `crates/wame/tests/cli_install_agent.rs`.
- [ ] T004 [P] One-shot sync mode in the tray, per contracts/tray-launch-modes.md and research R2: new
  `crates/wame-tray/src/launch.rs` with `pub enum LaunchMode { Menu, SyncOnce }` and `pub fn
  launch_mode<I: IntoIterator<Item = String>>(args: I) -> LaunchMode` (data-model.md "Tray launch mode"),
  plus `pub fn sync_once(bin: Option<&Path>) -> i32` that runs the existing Sync job through `runner.rs`
  and returns the exit code (1 when `bin` is None); register it in `crates/wame-tray/src/lib.rs`; in
  `crates/wame-tray/src/main.rs` call it before building the event loop and `std::process::exit` with its
  result. Add the "Launch modes" section to `specs/002-wame-tray/contracts/tray-cli.md`. Tests:
  `crates/wame-tray/tests/sync_once.rs` with a fake `wame` script (as in `runner_fake.rs`) recording its
  argv: `--sync-once` runs exactly `sync` once and returns its exit code (0, and 3 for a failing fake);
  missing binary → 1; `launch_mode` table (no args, unknown args, `--sync-once` anywhere). `tests/guarantees.rs`
  must still pass unchanged. Files: `crates/wame-tray/src/launch.rs`, `crates/wame-tray/src/lib.rs`,
  `crates/wame-tray/src/main.rs`, `crates/wame-tray/tests/sync_once.rs`,
  `specs/002-wame-tray/contracts/tray-cli.md`.

**Checkpoint**: from inside an app, the scheduled sync opens the app; the app can sync once and quit.

---

## Phase 3: User Story 1 - Install wame on a Mac with one installer (Priority: P1) 🎯 MVP

**Goal**: one `.pkg` installs the app, links `wame`, registers Claude, installs background sync and the
per-person login item, and starts the tray.

**Independent Test**: `scripts/package.sh` builds `dist/Wame.pkg`; installer scripts pass dry runs; the
owner installs it (quickstart §6).

- [ ] T005 [US1] `wame install --login-item` per contracts/cli-install-uninstall.md step 5a and research
  R3: add the flag in `crates/wame/src/cli/mod.rs`; in `crates/wame/src/cli/install.rs` refuse it before
  the prompt when not in an app, else write `dev.wame.tray.plist` (data-model.md "Per-person files",
  `dev.wame.tray.plist`) with mode 0600 when new, and bootout/bootstrap it (skipped under `WAME_TEST`).
  Update the synopsis and the `install` section of `specs/001-whatsapp-mcp-server/contracts/cli.md` with
  the canonical path rule, the in-app step 5 (from T003) and step 5a. Tests: new
  `crates/wame/tests/cli_install_login.rs` (refusal outside an app with exit 1 and no files written; in-app
  plist keys and values; new file mode 0600; existing file keeps its mode); add `--login-item` to the
  install flags in `crates/wame/tests/cli_help.rs`. Depends on T003. Files:
  `crates/wame/src/cli/install.rs`, `crates/wame/src/cli/mod.rs`, `crates/wame/tests/cli_install_login.rs`,
  `crates/wame/tests/cli_help.rs`, `specs/001-whatsapp-mcp-server/contracts/cli.md`.
- [ ] T006 [P] [US1] Package description files per contracts/package.md and research R5/R8:
  `packaging/Info.plist.in` (keys in data-model.md "Wame.app", `@VERSION@` placeholder),
  `packaging/component.plist` (`BundleIsRelocatable = false` for `Applications/Wame.app`),
  `packaging/distribution.xml`, `packaging/resources/welcome.html` (the exact notice `wame install`
  prints, plus the list of what will be set up) and `packaging/resources/conclusion.html` (Full Disk
  Access for Wame, restart Claude Desktop, "Run doctor"). Tests: new
  `crates/wame/tests/packaging_assets.rs`: `plutil -lint` on both plists (after substituting
  `@VERSION@` into a temp copy); required Info.plist keys and values; `distribution.xml` has
  `customize="never"`, `hostArchitectures="x86_64,arm64"`, minimum 13.0; welcome page contains the notice
  that `wame install` prints when answered `n` under a temp `HOME` (FR-009); conclusion page mentions Full
  Disk Access, Wame, restarting Claude Desktop, "Run doctor", `claude mcp list` and
  `wame install --claude-code --yes`. Files: `packaging/Info.plist.in`,
  `packaging/component.plist`, `packaging/distribution.xml`, `packaging/resources/welcome.html`,
  `packaging/resources/conclusion.html`, `crates/wame/tests/packaging_assets.rs`.
- [ ] T007 [P] [US1] Installer and uninstall scripts per contracts/package.md "Installer scripts" and
  research R9/R10: `packaging/scripts/preinstall`, `packaging/scripts/postinstall`, `packaging/uninstall.sh`
  (POSIX `sh`, executable, test overrides `WAME_PKG_CONSOLE_USER`, `WAME_PKG_UID`, `WAME_PKG_HOME`,
  `WAME_PKG_ROOT`, `WAME_PKG_DRY_RUN`). Tests: new `crates/wame/tests/packaging_scripts.rs`: `sh -n` on all
  three; executable bits; dry runs with a real user, `root` and an empty user asserting the printed `+ …`
  commands and exit 0 (postinstall: link into `<root>/Applications/Wame.app`, the `launchctl asuser … wame
  install --yes --launch-agent --login-item` line with HOME and PATH; with a fake login shell (an
  executable script given through a new test override `WAME_PKG_USER_SHELL`) that prints `/opt/fake/bin/claude`,
  PATH starts with `/opt/fake/bin`; with one that prints nothing, PATH is the default list; skipped per-person step logged;
  replaced non-matching link target logged); `uninstall.sh` refuses without root unless
  `WAME_PKG_DRY_RUN=1` simulates root via `WAME_PKG_ASSUME_ROOT=1`, removes the link only when it points
  into the app (create real symlinks under a temp `WAME_PKG_ROOT`), passes `--purge` through. Files:
  `packaging/scripts/preinstall`, `packaging/scripts/postinstall`, `packaging/uninstall.sh`,
  `crates/wame/tests/packaging_scripts.rs`.
- [ ] T008 [US1] `scripts/package.sh` per contracts/package.md "`scripts/package.sh`" and research
  R6–R8, with one extra test option `--prebuilt <dir>` (use `<dir>/wame` and `<dir>/wame-tray` instead of
  building; implies no lipo). Add `dist/` to `.gitignore`. Tests: new
  `crates/wame/tests/package_script.rs`, using a temp dir holding copies of the `wame` test binary
  (`CARGO_BIN_EXE_wame`) as both `wame` and `wame-tray`, `SIGN_IDENTITY=-`, and a temp output dir (add an
  `WAME_DIST_DIR` override, default `dist`): `--stage-only` yields the documented layout, `Info.plist` with
  the workspace version, `uninstall.sh` mode 0755, `codesign --verify --strict` passes, inner identifier
  `dev.wame.cli`; a full run produces `Wame-<v>.pkg` and `Wame.pkg` and `pkgutil --payload-files` lists
  `./Applications/Wame.app/Contents/MacOS/wame` and no path under `./Library` (FR-005). Depends on T006, T007. Files: `scripts/package.sh`,
  `.gitignore`, `crates/wame/tests/package_script.rs`.
- [ ] T009 (owner-run) [US1] Quickstart §5.1 (create the `wame Local Signing` certificate) and §6
  (install `dist/Wame.pkg` on the owner's Mac; every check in §6, including the background sync through
  the app within 15 minutes).

**Checkpoint**: US1 is usable from a locally built package.

---

## Phase 4: User Story 2 - Download the latest release (Priority: P1)

**Goal**: a `v*` tag publishes a signed release with a fixed latest link.

**Independent Test**: push `v0.1.0`; the release has the three assets; the latest link downloads.

- [ ] T010 [US2] `.github/workflows/release.yml` per contracts/release-pipeline.md "`release.yml`" and
  research R11 (version check, missing-secret refusal, gate, both targets, temporary keychain,
  `scripts/package.sh`, `lipo -archs` check, `SHA256SUMS`, `gh release create` with the three assets,
  keychain cleanup in `if: always()`, optional Developer ID path). Tests: new
  `crates/wame/tests/workflow_release.rs` using `support::repo_files`: triggers only on `push` tags `v*`;
  `permissions: contents: write`; every `uses:` pinned to a SHA; a step compares `GITHUB_REF_NAME` with
  the cargo version; a step fails when `MACOS_CERT_P12` is empty, ordered before `gh release create`;
  `gh release create` names `Wame.pkg`, the versioned pkg and `SHA256SUMS`; a keychain deletion step runs
  `if: always()`; a step runs `lipo -archs` on both binaries and checks for `x86_64` and `arm64` (FR-003). Depends on T002, T008. Files: `.github/workflows/release.yml`,
  `crates/wame/tests/workflow_release.rs`.
- [ ] T011 (owner-run) [US2] Quickstart §5.2 (export the certificate, set `MACOS_CERT_P12` and
  `MACOS_CERT_PASSWORD`) and §7.2–7.3 (tag `v0.1.0`, check the release, the latest link and the
  certificate leaf).

---

## Phase 5: User Story 3 - Updates keep working (Priority: P2)

**Goal**: installing N+1 over N keeps settings, registrations and the Full Disk Access grant.

**Independent Test**: install twice (automated), then the owner's upgrade (quickstart §8).

- [ ] T012 [US3] Idempotent re-install test in new `crates/wame/tests/cli_install_upgrade.rs`: with a copy
  of the `wame` test binary inside `<tmp>/Wame.app/Contents/MacOS/`, run `install --yes --launch-agent
  --login-item` twice under the same temp `HOME` with `WAME_TEST=1`: `config.toml` bytes unchanged after
  the second run, both plists byte-identical, Claude Desktop `mcpServers.whatsapp` identical and other keys
  kept, a second backup written. Depends on T005. Files: `crates/wame/tests/cli_install_upgrade.rs`.
- [ ] T013 (owner-run) [US3] Quickstart §8 (bump to 0.1.1, tag, install over 0.1.0, no new grant).

---

## Phase 6: User Story 4 - Uninstall cleanly (Priority: P2)

**Goal**: `wame uninstall` reverses the per-person setup; `uninstall.sh` (T007) removes the rest.

**Independent Test**: install under a temp `HOME`, uninstall, check what is gone and kept.

- [ ] T014 [US4] `wame uninstall [--purge] [--yes]` per contracts/cli-install-uninstall.md "`uninstall`"
  and research R10: new `crates/wame/src/cli/uninstall.rs`; subcommand in `crates/wame/src/cli/mod.rs`;
  reuse the `pub(crate)` helpers from `install.rs` (T003) and make `purge.rs`'s lock acquisition and
  symlink check `pub(crate)` for `--purge`. Add the synopsis line and an `uninstall` section to
  `specs/001-whatsapp-mcp-server/contracts/cli.md` (FR-017). Tests: new `crates/wame/tests/cli_uninstall.rs`
  under temp `HOME` with `WAME_TEST=1`: prompt refusal changes nothing and exits 1; removes only
  `mcpServers.whatsapp` and writes a backup; missing config/key → "nothing to remove", exit 0; malformed
  JSON → untouched, exit 1; both plists deleted; `claude` absent → command printed (fake `claude` on PATH →
  `mcp remove whatsapp` invoked); without `--purge` the app dir is kept and reported; `--purge` removes it
  entirely; `--purge` with the index lock held → `another sync is running`, exit 1, app dir intact;
  symlinked app dir refused; under `WAME_TEST` the output has a `skipped (test): …` line for each
  `launchctl bootout` (both labels) and for `pkill -x wame-tray`. Update `crates/wame/tests/cli_help.rs` (`uninstall` in the command list,
  `--purge`/`--yes` flags). Depends on T005. Files: `crates/wame/src/cli/uninstall.rs`,
  `crates/wame/src/cli/mod.rs`, `crates/wame/src/cli/purge.rs`, `crates/wame/tests/cli_uninstall.rs`,
  `crates/wame/tests/cli_help.rs`, `specs/001-whatsapp-mcp-server/contracts/cli.md`.
- [ ] T015 (owner-run) [US4] Quickstart §10 (uninstall with and without `--purge`).

---

## Phase 7: User Story 5 - Read about wame and get it, in English or Spanish (Priority: P2)

**Goal**: one self-contained bilingual page on GitHub Pages.

**Independent Test**: `site.rs` passes; the owner checks the published page (quickstart §7.4, §9).

- [ ] T016 [P] [US5] `site/index.html` per contracts/site.md and research R12: Part I "For friends, family
  and fools" / "Para amigos, familia y despistados" and Part II "Technical notes" / "Notas técnicas", every
  block paired by `data-pair`, inline CSS/JS only, inline SVG glyph (the same 36×36 mark as
  `crates/wame-tray/src/icon.rs`), no screenshots, facts taken from README.md and the contracts. Tests: new
  `crates/wame/tests/site.rs` using `support::repo_files`: pairing, fixed latest link, the seven tool
  names, no forbidden external reference, no `<script src` or stylesheet link, `localStorage` access inside
  `try`; style and language hooks present: `font-variant: small-caps`, a `max-width` of at most 36rem,
  `prefers-color-scheme: dark`, `@media print`, `navigator.language`, and the `html[data-lang]` hiding
  rule. Depends on T002. Files: `site/index.html`, `crates/wame/tests/site.rs`.
- [ ] T017 [P] [US5] `.github/workflows/pages.yml` per contracts/release-pipeline.md "`pages.yml`". Tests:
  new `crates/wame/tests/workflow_pages.rs`: triggers on push to `master` with `paths: site/**` and on
  `workflow_dispatch`; permissions `pages: write`, `id-token: write`; artifact path `site`; every `uses:`
  pinned. Depends on T002. Files: `.github/workflows/pages.yml`, `crates/wame/tests/workflow_pages.rs`.
- [ ] T018 (owner-run) [US5] Quickstart §5.3 (enable Pages), §7.4 (check the page) and §9 (friend path).

---

## Phase 8: User Story 6 - Every change is checked (Priority: P3)

**Goal**: the gate and the 1.89 build run on every push and PR.

**Independent Test**: `workflow_ci.rs` passes; a pushed branch shows the result (quickstart §7.1).

- [ ] T019 [P] [US6] `.github/workflows/ci.yml` per contracts/release-pipeline.md "`ci.yml`". Tests: new
  `crates/wame/tests/workflow_ci.rs`: triggers on `push` and `pull_request`; `permissions: contents: read`;
  runs `scripts/gate.sh`; installs `cargo-deny` at a pinned version; builds `-p wame` with `+1.89`; every
  `uses:` pinned. Depends on T002. Files: `.github/workflows/ci.yml`, `crates/wame/tests/workflow_ci.rs`.

---

## Phase 9: Polish & Cross-Cutting

- [ ] T020 README per FR-030: new sections "Install with the .pkg" (download link, Open Anyway, Full Disk
  Access for Wame, what gets set up), "Uninstall" (`wame uninstall`, `sudo …/uninstall.sh [--purge]`),
  "Releases" (tagging, secrets, one-time certificate creation per quickstart §5); the menu-bar section
  points to the installed app instead of launching from a terminal (keep the developer build note short).
  Tests: new `crates/wame/tests/docs_readme.rs`: the three headings exist; the latest link is present; the
  phrase "Keep the launching shell open" is gone. Depends on T005, T008, T014. Files: `README.md`,
  `crates/wame/tests/docs_readme.rs`.
- [ ] T021 Run quickstart §1–§4 on the epic branch and fix what fails, within the files of the task that
  owns the failing behaviour (report BLOCKED when a fix would cross task files). Depends on T001–T020
  except owner-run tasks. Files: as reported.
- [ ] T022 (claude-run) Close beads wame-r2j and wame-575 as covered by this feature, and link the epic to
  them. Files: none.

---

## Dependencies & Execution Order

- T001, T002 first (T002 is needed by T010, T016, T017, T019).
- T003 → T005 → T012, T014 → T020. T004 is independent of T003.
- T006 ∥ T007 → T008 → T010.
- T016, T017, T019 run in parallel after T002.
- Owner-run: T009 after T005–T008; T011 after T010 and T009; T013 after T011; T015 after T014 and T009;
  T018 after T016, T017.
- T021 after every agent task; T022 last.

### File map (dispatch-time disjointness)

| Task | Files |
|---|---|
| T002 | `crates/wame/tests/support/{repo_files.rs,mod.rs}`, `crates/wame/tests/repo_files_helpers.rs` |
| T003 | `crates/wame/src/cli/install.rs`, `crates/wame/tests/cli_install_agent.rs` |
| T004 | `crates/wame-tray/src/{launch.rs,lib.rs,main.rs}`, `crates/wame-tray/tests/sync_once.rs`, `specs/002-wame-tray/contracts/tray-cli.md` |
| T005 | `crates/wame/src/cli/{install.rs,mod.rs}`, `crates/wame/tests/{cli_install_login.rs,cli_help.rs}`, `specs/001-whatsapp-mcp-server/contracts/cli.md` (after T003) |
| T006 | `packaging/{Info.plist.in,component.plist,distribution.xml,resources/*}`, `crates/wame/tests/packaging_assets.rs` |
| T007 | `packaging/scripts/*`, `packaging/uninstall.sh`, `crates/wame/tests/packaging_scripts.rs` |
| T008 | `scripts/package.sh`, `.gitignore`, `crates/wame/tests/package_script.rs` |
| T010 | `.github/workflows/release.yml`, `crates/wame/tests/workflow_release.rs` |
| T012 | `crates/wame/tests/cli_install_upgrade.rs` |
| T014 | `crates/wame/src/cli/{uninstall.rs,mod.rs,purge.rs}`, `crates/wame/tests/{cli_uninstall.rs,cli_help.rs}`, `specs/001-whatsapp-mcp-server/contracts/cli.md` (after T005) |
| T016 | `site/index.html`, `crates/wame/tests/site.rs` |
| T017 | `.github/workflows/pages.yml`, `crates/wame/tests/workflow_pages.rs` |
| T019 | `.github/workflows/ci.yml`, `crates/wame/tests/workflow_ci.rs` |
| T020 | `README.md`, `crates/wame/tests/docs_readme.rs` |

## Parallel Example

After T001/T002: dispatch T003, T004, T006, T007, T016, T017, T019 together (disjoint files). Then T005
and T008; then T010, T012, T014; then T020, T021.

## Implementation Strategy

MVP = Phases 1–3 (a locally built `Wame.pkg` that installs and works, T009). Then US2 (releases), US3
(upgrade proof), US4 (uninstall), US5 (site), US6 (CI), polish.

### Story → FR coverage

| Story | FRs | Tasks |
|---|---|---|
| Foundational | FR-010 | T003, T004 |
| US1 | FR-001–009, FR-008a, FR-011, FR-012, FR-023, FR-031 | T005–T009 |
| US2 | FR-019–022 | T010, T011 |
| US3 | (SC-003) | T012, T013 |
| US4 | FR-013–017 | T007 (script), T014, T015 |
| US5 | FR-024–029 | T016–T018 |
| US6 | FR-018 | T019 |
| Polish | FR-030 | T020–T022 |
