# Feature Specification: wame installer, release pipeline and download site

**Feature Branch**: `spec/wame-installer`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: the approved plan in `specs/input/wame-installer.md`. In short: a macOS
installer package that puts wame and its menu-bar app on a Mac in one double-click and sets everything up;
a GitHub Actions pipeline that tests every change and publishes the installer as a release when a version
tag is pushed; and a self-contained, bilingual (English/Spanish), minimal academic-style web page on
GitHub Pages with a plain-language part for friends and family and a technical part.

## Clarifications

### Session 2026-11-30

- Q: If macOS attributes the background sync to the inner `wame` command rather than to Wame, how is Full
  Disk Access for the background sync handled? → A: The background sync runs through the app: the
  scheduled job opens Wame in a one-shot mode that runs `wame sync` and quits, so one grant to Wame always
  covers it. `sync` is already one of the menu-bar app's five allowed commands, so the constitution's
  command list is unchanged. (operator)
- Q: Does `wame uninstall --purge` also delete `config.toml` and the wame data folder? → A: Yes. `--purge`
  removes the whole wame data folder including `config.toml`; without `--purge` everything in it is
  kept. (operator)
- Q: Does the login item start the menu-bar app for every user account or only for the installing person?
  → A: Only for the installing person: a per-person login item written by a new `wame install` option
  during the per-person setup, and removed by `wame uninstall`. (operator)
- Q: What is the Spanish title of Part I? → A: "Para amigos, familia y despistados". (orchestrator,
  recommended)
- Q: What does the installer do when `/usr/local/bin/wame` exists and is not a link into the app? → A:
  Replace it with the link and log the replaced target. (orchestrator, recommended)
- Q: Does the web page include screenshots? → A: No; only the inline menu-bar glyph as SVG.
  (orchestrator, recommended)
- Q: What is the first release version? → A: 0.1.0, the current workspace version. (orchestrator,
  recommended)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Install wame on a Mac with one installer (Priority: P1)

A person (the owner, or a friend the owner sends the link to) downloads one installer file, opens it and
clicks through it. When it finishes, the wame menu-bar app is running, it will start again at every
login, `wame` works in any terminal, Claude Desktop and Claude Code know about wame, and WhatsApp history
syncs in the background. The person only has to switch on Full Disk Access for the app once, as the last
page of the installer explains, and restart Claude Desktop.

**Why this priority**: this is the feature. Today wame only runs from a developer build in a terminal.

**Independent Test**: build the installer locally, install it on a Mac (or a second user account), then
check each outcome listed in the scenarios.

**Acceptance Scenarios**:

1. **Given** a Mac without wame, **When** the person runs the installer to the end, **Then** the app is in
   the Applications folder, its menu-bar icon is visible, and no Dock icon or window appears.
2. **Given** the installer finished, **When** the person opens a new terminal and runs `wame config
   --path`, **Then** the installed wame runs (resolved through `/usr/local/bin/wame`) and prints the
   config path.
3. **Given** the installer finished, **When** the person opens Claude Desktop's and Claude Code's MCP
   settings, **Then** both list the `whatsapp` server, pointing at the installed wame inside the app.
4. **Given** the installer finished, **Then** the background sync is installed and runs on the existing
   schedule (every 15 minutes), by opening Wame in its one-shot sync mode, which shows no menu-bar icon
   and quits when the sync ends.
5. **Given** the installer finished, **When** the person who installed it logs out and in again or
   restarts the Mac, **Then** the menu-bar app starts on its own, and System Settings → Login Items lists
   it as "Wame". Other user accounts on the same Mac are not affected.
6. **Given** the person switched on Full Disk Access for Wame as the installer's last page says, **When**
   they choose "Run doctor" in the menu, **Then** every check reports ok.
7. **Given** the installer's first pages, **Then** they show the same privacy notice that `wame install`
   prints, before anything is changed.
8. **Given** an installer run while nobody is logged in to the desktop (for example a remote install),
   **Then** the system-wide parts are installed and the per-person setup is skipped and logged, without
   failing the install.

---

### User Story 2 - Download the latest release (Priority: P1)

A friend gets one link. It always downloads the newest installer. The owner publishes a new version by
pushing a version tag; nothing else is manual.

**Why this priority**: without a download, friends cannot install, and building locally needs Rust.

**Independent Test**: push a version tag to the repository and check that a release appears with the
installer and its checksums, and that the "latest" link downloads it.

**Acceptance Scenarios**:

1. **Given** the owner pushes tag `v0.1.0` whose version matches the project's version, **When** the
   pipeline finishes, **Then** a release `v0.1.0` exists with `Wame.pkg`, `Wame-0.1.0.pkg` and a checksum
   file, plus generated release notes.
2. **Given** a tag whose version differs from the project's version, **When** the pipeline runs, **Then**
   it fails before building and publishes nothing.
3. **Given** any release exists, **When** someone opens the fixed "latest" download link, **Then** they get
   the newest `Wame.pkg`.
4. **Given** a friend downloaded the installer in a browser, **When** macOS blocks it the first time,
   **Then** the website's instructions ("Open Anyway" in System Settings) are enough to install it.
5. **Given** a release was built by the pipeline and another build was made on the owner's Mac, **Then**
   both carry the same signing identity.

---

### User Story 3 - Updates keep working (Priority: P2)

The person installs a newer version over an older one. The menu-bar app restarts with the new version,
their settings and index are kept, and they do not have to switch on Full Disk Access again.

**Why this priority**: the first install is worth little if each update breaks access or loses settings.

**Independent Test**: install version N, grant Full Disk Access, install version N+1, then sync and run
doctor without granting anything again.

**Acceptance Scenarios**:

1. **Given** version N installed and granted, **When** the person installs version N+1, **Then** the
   running menu-bar app is stopped before the copy and the new one is running afterwards.
2. **Given** an upgrade, **Then** `config.toml`, the index and the Claude registrations are kept (the
   registrations now point at the same installed path).
3. **Given** an upgrade, **When** a sync runs, from the menu or from the background schedule, **Then** it
   reads WhatsApp's database without a new Full Disk Access grant.

---

### User Story 4 - Uninstall cleanly (Priority: P2)

The person wants wame gone. One documented command removes the app, the login item, the background
sync, the `wame` command and the Claude registrations. Their own settings are kept unless they ask for
their data to be removed too.

**Why this priority**: friends need a way out, and nothing should be left running.

**Independent Test**: install, then run the uninstall command, then check that every item the installer
added is gone, except what the person chose to keep.

**Acceptance Scenarios**:

1. **Given** wame installed, **When** the person runs `wame uninstall`, **Then** it shows what it will
   remove, asks for confirmation, and on `y` removes the Claude Desktop entry (keeping a backup of that
   file), the Claude Code registration (or prints the command when `claude` is not installed), the
   background sync and the login item, and quits the running menu-bar app.
2. **Given** `wame uninstall --purge`, **Then** it also removes the whole wame data folder: the index,
   snapshots, audit log and `config.toml`.
3. **Given** the person runs the documented uninstall script with administrator rights, **Then** it runs
   `wame uninstall` for them, and also removes the app and the `wame` command from the PATH (only if that
   command points into the app), and the system forgets the package.
4. **Given** the uninstall finished, **Then** no wame process keeps running and nothing starts at the
   next login.
5. **Given** `wame uninstall` without `--yes` and an answer other than `y`, **Then** nothing changes and
   it exits 1, as `install` does.

---

### User Story 5 - Read about wame and get it, in English or Spanish (Priority: P2)

A friend opens the wame web page. Part I explains in plain words what wame does, what they need, how to
download and install it, what they can ask Claude, what stays private and how to remove it. Part II
explains, for technical readers, how it works, what it changes on the Mac, its guarantees, and how to
verify a download or build from source. A switch shows the page in English or Spanish.

**Why this priority**: the friends audience needs plain instructions; technical readers need to trust it.

**Independent Test**: open the published page, switch languages, follow Part I on a second Mac, and check
the page makes no request to any other site.

**Acceptance Scenarios**:

1. **Given** the page, **When** it loads, **Then** it loads nothing from any other host (no fonts,
   scripts, images or analytics).
2. **Given** a browser set to Spanish, **When** the page first loads, **Then** it shows Spanish; the
   switch changes the language and the choice is remembered on the next visit.
3. **Given** JavaScript is turned off, **Then** both languages are shown, one after the other.
4. **Given** the page, **Then** Part I and Part II each exist in both languages, with the same sections.
5. **Given** the download button, **Then** it points at the fixed "latest" installer link.
6. **Given** a phone screen or dark mode, **Then** the page stays readable, and it prints cleanly.

---

### User Story 6 - Every change is checked (Priority: P3)

The maintainer pushes a change or opens a pull request. The full test gate runs automatically, including
the dependency ban the constitution requires CI to enforce, and the core still builds on its minimum
Rust version.

**Why this priority**: it protects releases, and it fulfils the constitution's "CI MUST enforce the ban".

**Independent Test**: push a branch and check the gate job runs and its result shows on the commit.

**Acceptance Scenarios**:

1. **Given** a push or pull request, **Then** the gate (format, lint, tests, dependency and licence
   checks) runs and must pass.
2. **Given** a push or pull request, **Then** the `wame` package also builds with its declared minimum
   Rust version.
3. **Given** a change to the web page on the main branch, **Then** the published page updates without a
   manual step.

### Edge Cases

- The installer runs while the menu-bar app is running (upgrade): the app is stopped first and restarted.
- `/usr/local/bin` does not exist (common on Apple Silicon Macs): the installer creates it.
- `/usr/local/bin/wame` already exists and is not a link into the app (for example a Homebrew or
  developer copy): the installer replaces it with the link and logs the replaced target; the uninstall
  script only removes a link that points into the app.
- A background sync is due while the menu-bar app is already running: the one-shot mode starts as a
  separate short-lived instance and does not disturb the running one; if a sync is already running, the
  existing "another sync is running" outcome applies and the one-shot instance quits.
- `wame install --launch-agent` is run from a developer build (not inside an app): the scheduled job
  runs that `wame sync` directly, as today; the login-item option is refused with a clear message,
  because there is no app to start.
- `claude` (Claude Code) is installed outside the usual folders: the installer finds it through the
  person's login shell. If it still is not found, the Claude Code step prints the registration command
  instead of failing (as `wame install` does today), and the installer's last page tells Claude Code
  users how to check (`claude mcp list`) and the one command to run if `whatsapp` is missing.
- Claude Desktop is not installed: its config file is created as `wame install` does today.
- An earlier developer setup registered wame from a build folder: the installer's registration replaces
  it with the installed path.
- The person never grants Full Disk Access: the app runs, "Run doctor" explains the fix, syncs fail with
  the existing permission message; nothing else breaks.
- Nobody is logged in when the installer runs: per-person steps are skipped and logged (Story 1, #8).
- The pipeline runs without the signing secrets (for example on a fork): the build signs ad hoc and the
  release step does not run.
- Another user account on the same Mac logs in: no wame menu-bar app starts for them (the login item is
  per person); they can run `wame install` themselves.

## Requirements *(mandatory)*

### Functional Requirements

**App bundle**

- **FR-001**: The build MUST produce an app named "Wame" whose executable is the menu-bar app and which
  contains the `wame` command next to it, so the menu-bar app finds wame without any setting.
- **FR-002**: The app MUST identify itself as a background (menu-bar only) app, show no Dock icon, carry
  the project's version, and state the minimum macOS version it supports.
- **FR-003**: Both executables in the app MUST run natively on Apple Silicon and Intel Macs.
- **FR-004**: The app and the `wame` command inside it MUST be code-signed, inside first, with one
  configurable identity. The default is the owner's self-signed identity; an ad-hoc signature is used when
  no identity is configured; a Developer ID identity plus notarization is used when its settings are
  provided.

**Installer package**

- **FR-005**: The build MUST produce one installer package that installs the app into the Applications
  folder. It installs no system-wide login item.
- **FR-006**: After copying, the installer MUST make `wame` available on the default PATH by linking it
  from `/usr/local/bin`, creating that folder when missing, and replacing (and logging) any other file
  there.
- **FR-007**: After copying, for the person logged in to the desktop, the installer MUST run the
  installed `wame install` with the launch-agent and login-item options and without its prompt, as that
  person, with their home folder and a PATH that includes the usual places of `claude` plus the folder
  where that person's login shell finds `claude`. The menu-bar app
  MUST be running for them when the installer ends.
- **FR-008**: Before copying, the installer MUST stop the logged-in person's running menu-bar app and
  unload their login item, so an upgrade replaces it cleanly.
- **FR-008a**: `wame install` MUST gain a login-item option that, when `wame` runs from inside an app,
  writes a per-person login item that opens that app at login (shown as "Wame" in System Settings →
  Login Items) and starts it now. When `wame` does not run from inside an app, the option MUST fail with
  a clear message and change nothing. The CLI contract MUST describe the option.
- **FR-009**: The installer's welcome pages MUST show the same privacy notice text that `wame install`
  prints; a test MUST fail when the two differ. Its last page MUST tell the person to switch on Full Disk
  Access for Wame and to restart Claude Desktop, mention "Run doctor", and tell Claude Code users how to
  check the registration (`claude mcp list`) and the command to run if `whatsapp` is missing.
- **FR-010**: A single Full Disk Access grant to Wame MUST let both the menu-bar app's syncs and the
  background sync read WhatsApp's database. To guarantee this, the background sync MUST run through the
  app:
  - The menu-bar app MUST gain a one-shot sync mode, started by a launch argument, that shows no
    menu-bar icon and no window, runs `wame sync` (an allowed command), and quits with the sync's exit
    status. It writes no files.
  - When `wame install --launch-agent` runs from inside an app, the scheduled job it writes MUST open
    that app as a new instance in the one-shot mode, on the existing 15-minute schedule; when not inside
    an app, it MUST keep running `wame sync` directly, as today.
  - The CLI contract and the menu-bar app's contract MUST describe these behaviours.
- **FR-011**: When no person is logged in to the desktop, or the logged-in user is root, the installer
  MUST skip the per-person steps, log that it skipped them, and still succeed.
- **FR-012**: Everything the installer runs after copying MUST be logged to the system installer log.

**Uninstall**

- **FR-013**: `wame uninstall` MUST reverse what `wame install` set up: remove the `whatsapp` entry from
  Claude Desktop's config (backing up the file first and writing it atomically, as install does), remove
  the Claude Code registration (or print the command when `claude` is not found), stop and delete the
  background sync, stop and delete the login item, and quit the running menu-bar app. It MUST print what
  it removed and what it kept.
- **FR-014**: `wame uninstall` MUST ask for confirmation unless `--yes` is given, and change nothing and
  exit 1 on any answer other than `y`.
- **FR-015**: `wame uninstall --purge` MUST also remove the whole wame data folder (index, snapshots,
  audit log, `config.toml` and the folder itself), with the same safety rules as `wame purge` (refuse
  while a sync holds the lock; refuse when the folder is a symlink). Without `--purge` it MUST keep
  everything in that folder.
- **FR-016**: The app MUST include an uninstall script, run with administrator rights, that runs
  `wame uninstall --yes` as the logged-in person (passing `--purge` when the script is given `--purge`), then removes the PATH link
  (only when it points into the app), the app itself, and the package's install record.
- **FR-017**: The CLI contract document MUST describe `wame uninstall` with its options, output and exit
  codes.

**Release pipeline**

- **FR-018**: On every push and pull request, a pipeline MUST run the project's full gate (format, lint,
  tests, dependency bans and licences) and build the `wame` package with its declared minimum Rust
  version.
- **FR-019**: On a pushed tag `v<version>`, a pipeline MUST check the tag matches the project version,
  run the gate, build the universal app and the installer, sign them with the owner's identity taken from
  the repository's secrets (kept only for the duration of the job), write SHA-256 checksums, and publish
  a release named after the tag with `Wame.pkg`, `Wame-<version>.pkg`, the checksum file and generated
  release notes.
- **FR-020**: The fixed link `…/releases/latest/download/Wame.pkg` MUST always download the newest
  release's installer.
- **FR-021**: When the Developer ID settings exist as secrets, the release pipeline MUST sign with them and
  notarize the installer instead; without them it MUST use the self-signed identity; without any signing
  secret it MUST NOT publish.
- **FR-022**: Every third-party pipeline action MUST be pinned to an exact commit, and every job MUST have
  only the permissions it needs.
- **FR-023**: The same packaging script MUST work on the owner's Mac and in the pipeline, producing the
  same layout.

**Website**

- **FR-024**: The website MUST be one self-contained page that loads nothing from any other host, styled
  in a minimal academic way (serif type, narrow column, numbered small-caps section headings, light rule
  tables), readable on phones, in dark mode and in print. It has no screenshots; its only image is the
  menu-bar glyph drawn inline.
- **FR-025**: Every content block MUST exist in English and Spanish. A switch MUST change the language;
  the first language MUST follow the browser's language, and the last choice MUST be remembered. Without
  JavaScript both languages MUST show.
- **FR-026**: Part I ("For friends, family and fools" / "Para amigos, familia y despistados") MUST cover, in plain words: what wame does; what is
  needed; a download button to the latest installer; installing in a few steps, including "Open Anyway"
  and Full Disk Access; example questions to ask Claude; what stays private; how to uninstall.
- **FR-027**: Part II (technical) MUST cover: how it works (snapshot, index, MCP over stdio); the seven
  MCP tools; the CLI commands; configuration and scope; the guarantees (never touches WhatsApp's files, no
  network code, file modes, audit log without message text); what the installer changes on the Mac; how to
  verify a download (checksum, package signature, code signature); building from source; the release
  pipeline; a link to the repository.
- **FR-028**: A test in the gate MUST check that every English block has a Spanish counterpart, that the
  download link is the fixed latest link, that the tool list names exactly the seven MCP tools, and that
  the page references no external resource other than links to the repository's host.
- **FR-029**: A pipeline MUST publish the page to the repository's free GitHub Pages address when the page
  changes on the main branch, and on demand. Only the page's own folder is published.

**Documentation and signing setup**

- **FR-030**: The README MUST gain "Install with the .pkg", "Uninstall" and "Releases" sections, replace
  the advice to launch the menu-bar app from a terminal with the installed app, and document how the
  owner creates the self-signed identity once and stores it as repository secrets.
- **FR-031**: The packaging configuration (app description, login item, installer scripts and pages) MUST
  be checked by tests in the gate: the property lists are valid and contain the required keys, and the
  installer scripts pass a shell syntax check.

### Key Entities

- **Wame app**: the installed menu-bar app; holds the menu-bar executable and the `wame` command; has a
  version, a bundle identity and a code signature.
- **Installer package**: the file a person downloads; installs the app and the PATH link, then runs the
  per-person setup; has a package identity and version.
- **Release**: a published version, named after its tag, holding the versioned and the fixed-name
  installer plus checksums.
- **Signing identity**: the owner's certificate used locally and in the pipeline; its stability is what
  keeps Full Disk Access valid across updates.
- **Login item**: the per-person entry, written by `wame install`, that opens the app at that person's
  login.
- **Background sync**: the existing per-person scheduled sync installed by `wame install --launch-agent`;
  from an installed app it opens Wame in its one-shot sync mode.
- **Website**: one page, two parts, two languages.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A person with no developer tools goes from opening the download link to a working menu-bar
  icon in under 3 minutes, without typing any command.
- **SC-002**: After the one Full Disk Access grant and a Claude Desktop restart, "Run doctor" reports every
  check ok and Claude lists the seven wame tools.
- **SC-003**: Installing a newer version over an older one needs zero new permission grants, and keeps
  100% of the person's settings and index.
- **SC-004**: After uninstall (without purge), nothing of wame runs or starts at login, and the only wame
  files left are the person's settings, data and the config backups.
- **SC-005**: Pushing a version tag publishes a downloadable release without any other manual step, in
  under 30 minutes.
- **SC-006**: The web page makes zero requests to other hosts, and 100% of its content exists in both
  languages.
- **SC-007**: A friend following only Part I of the page installs wame successfully on the first try.
- **SC-008**: Every push and pull request shows a gate result.

## Assumptions

- Audience: the owner and a few people they send the link to; no public release or Apple Developer
  account for now (a Developer ID can be added later through settings only).
- Supported Macs: macOS 13 or later, Apple Silicon and Intel.
- The repository is public, so releases and the GitHub Pages site are free and anyone with the link can
  download.
- The owner creates the self-signed identity once and stores it, with its password, as repository
  secrets; enabling GitHub Pages is a one-time owner step.
- A self-signed identity does not avoid the first "Open Anyway" step for downloaded installers; it does
  keep the Full Disk Access grant stable across updates.
- The installer runs `wame install` as it exists today (notice, default config, Claude Desktop, Claude
  Code, background sync), non-interactively, plus the new login-item option; from inside an app the
  background sync's scheduled job opens the app (FR-010).
- The menu-bar app already finds the `wame` next to it; its only change is the one-shot sync mode, which
  stays inside its five allowed commands, opens no network connection and writes no files.
- After a sync started by Claude Desktop's own wame server, Full Disk Access is Claude Desktop's, as
  today; that path is unchanged by this feature.
- No custom app icon in this version; the system's generic app icon is used.
- The installed app and the `wame` command are never written to by wame itself.
- Starting "Sync now" through the system scheduler (wame-3vu) stays a separate follow-up.
