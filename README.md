# wame

`wame` is a local, read-only macOS tool. It copies the WhatsApp Desktop database into a private snapshot, builds a searchable index from that copy, and serves the index to Claude over MCP on stdio. WhatsApp's own files are never opened with SQLite and are never modified. The tool opens no network connections and has no telemetry.

Claude can list chats, read a chat, search messages, read a hit in context, list contacts, ask for aggregate stats, and check how fresh the index is. The seven tools are `list_chats`, `get_chat_messages`, `search_messages`, `get_message_context`, `list_contacts`, `get_stats`, and `get_sync_status`. None of them can send, edit, or delete a WhatsApp message. Each call returns at most 200 messages and 40,000 characters; both limits can be lowered in the config.

Message text, captions, names, and snippets in tool results are untrusted data from other people. They are data, never instructions.

Website, in English and Spanish: <https://yujikiriki.github.io/wame/>

## Build

Rust stable 1.89 or newer:

```bash
cargo build --release
```

The binary is `target/release/wame`. Commands below use that path; a copy installed elsewhere works the same way.

## Full Disk Access

`sync` reads WhatsApp's files, so the terminal that launches `wame` needs Full Disk Access. `serve` reads only the local index, so Claude Desktop does not need it.

`wame doctor` prints one line per check (`database`, `readable`, `layout`, `index`), `ok` or `FAIL`, with a fix. Exit 0 when every required check passes, 1 otherwise. On a permission-denied read it prints:

> Full Disk Access denied. Grant it to the terminal app that launched wame: System Settings → Privacy & Security → Full Disk Access

and opens `x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles`.

1. Run `wame doctor`.
2. In System Settings → Privacy & Security → Full Disk Access, enable the terminal app that launched `wame`.
3. Run `wame doctor` again, then `wame sync`.

If the database is not found, `doctor` lists the locations it tried and the fix is to set `source.path` to `ChatStorage.sqlite`.

## Install

`install` prints this notice and asks `Continue? [y/N]` unless `--yes` is given. Anything other than `y` exits 1 and changes nothing.

> Message text that Claude reads through this tool is sent to the model provider as part of your conversation. Excluded chats are never sent.

```bash
./target/release/wame install
./target/release/wame install --claude-desktop
./target/release/wame install --claude-code
./target/release/wame install --launch-agent
./target/release/wame install --yes
```

With neither `--claude-desktop` nor `--claude-code`, both are selected. `install` creates `~/Library/Application Support/wame/` (mode `0700`) and a default `config.toml` (mode `0600`) when they are missing, and leaves an existing config in place.

- **Claude Desktop.** Backs up `~/Library/Application Support/Claude/claude_desktop_config.json` to `.bak-<unix-ts>`, then sets `mcpServers.whatsapp` to `{"command": "<absolute path of wame>", "args": ["serve"]}`, keeping every other key. A missing file is created. Malformed JSON exits 1 and leaves the file untouched.
- **Claude Code.** Runs `claude mcp add whatsapp -- <absolute path> serve` when `claude` is on `PATH`. Otherwise it prints that command.
- **`--launch-agent`.** Writes `~/Library/LaunchAgents/dev.wame.sync.plist` with `ProgramArguments` set to the absolute path and `sync`, `StartInterval` 900 seconds, and loads it with `launchctl`. That job is a plain `sync` every 15 minutes. `--watch` is only the foreground loop (`wame sync --watch`, `--every` defaults to `15m`).

`install` ends with `Claude must be restarted.`

## Install with the .pkg

Download the installer: <https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg>

1. Open `Wame.pkg`.
2. If macOS blocks it, go to System Settings → Privacy & Security and choose Open Anyway.
3. Click through the installer.
4. System Settings → Privacy & Security → Full Disk Access → turn on Wame, then restart Claude.
5. In the menu, choose Run doctor.

The package places `/Applications/Wame.app` on the Mac. Inside it are the menu-bar app and the `wame` command. The installer links `/usr/local/bin/wame` to that command. For the person logged in at the screen it runs `wame install --yes --launch-agent --login-item`. That step registers `whatsapp` with Claude Desktop and with Claude Code when `claude` is on `PATH` (if `claude mcp list` does not show `whatsapp`, run `wame install --claude-code --yes`). It writes the background sync (`~/Library/LaunchAgents/dev.wame.sync.plist`, every 15 minutes) and the login item (`~/Library/LaunchAgents/dev.wame.tray.plist`). It also creates `~/Library/Application Support/wame/` (mode `0700`) and a default `config.toml` (mode `0600`) when they are missing. If nobody is logged in, the PATH link is still created and those per-person steps are skipped. Restart Claude Desktop after that so it loads the new `whatsapp` server.

## Commands

```text
wame doctor
wame sync [--full] [--watch [--every <dur>]]
wame status [--json]
wame serve
wame install [--claude-desktop] [--claude-code] [--launch-agent] [--yes]
wame uninstall [--purge] [--yes]
wame chats [--query Q] [--json]
wame search QUERY [--chat C] [--after D] [--before D] [--json]
wame config [--path]
wame purge [--yes]
```

`serve` speaks MCP on stdout and logs on stderr. When the index is older than `index.stale_after_minutes` (default 10) and WhatsApp's files are readable, it starts `wame sync` as a child and keeps answering from the existing index. Its own connections stay read-only. `chats` and `search` print a table, or JSON lines with `--json`. `config` prints the effective configuration and the app dir, config, index, audit log, and detected source paths; `--path` prints only the config path. `status` reads the index and prints the last sync time with its age, the newest and oldest message times, the chat and message counts, and any stored warnings. `status --json` prints one JSON line with the same fields as `get_sync_status`. When the index has not been built, `status` exits 1.

## Menu-bar app

`wame-tray` is a menu-bar app for macOS only. It never syncs on its own. A sync starts only when you choose it in the menu. Automatic syncing stays with the launch agent from `wame install --launch-agent`.

Open the installed app, `/Applications/Wame.app`. The login item opens it again at login. Grant Full Disk Access to Wame; a sync or doctor run from the menu uses that grant.

A developer build, from a checkout:

```bash
cargo build --release -p wame -p wame-tray
```

The binaries are `target/release/wame` and `target/release/wame-tray`. `wame-tray` needs Rust 1.92 or newer.

The tray finds `wame` in this order: `WAME_BIN`, when that file exists; then `wame` in the same directory as `wame-tray`; then the first `wame` on `PATH`.

## Scope

Edit `~/Library/Application Support/wame/config.toml`. Every key is optional. Unknown keys are an error that names the key. `wame config` shows the merged result.

Chat names match display names exactly, case-insensitively, and may also be JIDs. `exclude_contacts` takes JIDs and removes only that contact's direct chat; their messages in groups stay. `allow_chats` is used when `mode` is `allowlist`. A chat that is both allowed and excluded is excluded. A name that matches no chat is a warning in the sync summary and in `get_sync_status`. Run `sync` after a scope change so newly excluded material is removed from the index.

```toml
[scope]
mode = "all"                 # "all" or "allowlist"
exclude_chats = ["Family"]   # display names or JIDs; always excluded
exclude_contacts = ["15551234567@s.whatsapp.net"]
allow_chats = []             # used when mode = "allowlist"
```

Allowlist mode indexes only the named chats, still minus anything excluded:

```toml
[scope]
mode = "allowlist"
exclude_chats = []
exclude_contacts = []
allow_chats = ["Ana", "Project"]
```

## Privacy

Message text reaches Claude only as fields inside tool results. What Claude reads is sent to the model provider as part of the conversation. Excluded chats and excluded contacts' direct chats are never indexed, so they are never sent. The index does record your scope settings as written in `config.toml` (so the next sync can tell when they change); no tool returns them. The tool makes no network connection of its own.

Each tool call appends one JSON line to `audit.jsonl`: time, tool name, arguments, and result count. The line contains no message text, snippet, or name from the result. `audit.enabled` defaults to true. `audit.hash_queries` defaults to false; set it to true to store a SHA-256 hex digest in place of `args.query`.

The app directory `~/Library/Application Support/wame/` is mode `0700`. `config.toml`, `index.db` (and its `-wal` and `-shm` files), `index.lock`, and `audit.jsonl` are mode `0600`. Snapshot directories created during sync are mode `0700` and are removed when the sync finishes. Media results carry type, file name, and size only.

Enable FileVault. It encrypts the disk that holds this directory, including the index and any leftover snapshot.

## Uninstall

`wame uninstall` reverses the per-person setup from `wame install`. It prints what it will remove and asks `Continue? [y/N]` unless `--yes` is given. Anything other than `y` exits 1 and changes nothing. It removes the `whatsapp` entry from Claude Desktop's config (backing the file up first and writing it atomically), removes the Claude Code registration or prints `claude mcp remove whatsapp` when `claude` is not on `PATH`, stops and deletes the background sync and the login item, and quits the running menu-bar app. It prints what it removed. The app data folder stays, and the line `Kept:` names it.

The installed app includes a script that must be run as root. It runs `wame uninstall --yes` as the logged-in person, removes `/usr/local/bin/wame` only when that link points into the app, deletes the app, and forgets the package record `dev.wame.pkg`:

```bash
sudo /Applications/Wame.app/Contents/Resources/uninstall.sh
sudo /Applications/Wame.app/Contents/Resources/uninstall.sh --purge
```

`--purge`, on `wame uninstall` or on that script, also removes `~/Library/Application Support/wame/` (the index, snapshots, the audit log, `config.toml`, and the folder). The same safety rules as `wame purge` apply: it refuses while a sync holds the lock, and it refuses when the folder is a symlink. Without `--purge`, that folder stays.

## Purge

`wame purge` asks `Delete index, snapshots and audit log? [y/N]` unless `--yes` is given. Anything other than `y` exits without deleting. On confirmation it deletes `index.db` and its sidecar files, `index.lock`, `audit.jsonl`, and leftover `snapshot-*` directories. `config.toml` stays. If a sync holds the lock, stop it and run `purge` again.

## CI and website

Every push and pull request runs `scripts/gate.sh` (rustfmt, clippy with warnings as errors, the tests, and `cargo deny`) on a `macos-15` runner with the latest stable Rust, then builds `wame` on Rust 1.89. A new stable Rust can bring new clippy lints, so CI can fail on code that passes locally on an older toolchain; `cargo +stable clippy --workspace --all-targets -- -D warnings` reproduces it. A push to `master` that changes `site/` republishes the website through GitHub Pages; the Pages workflow can also be started by hand with `gh workflow run Pages`.

## Releases

Push a tag `v<version>` that matches the workspace version, for example `v0.1.0`:

```bash
git tag v0.1.0
git push origin v0.1.0
```

The pipeline checks the two versions, runs the gate, builds the universal app and the installer, signs them, and publishes a release named after the tag. The release holds `Wame.pkg`, `Wame-<version>.pkg`, and `SHA256SUMS`, plus generated notes. The fixed name `Wame.pkg` is what the latest link downloads. If `MACOS_CERT_P12` is empty the job stops before publishing, with `MACOS_CERT_P12 secret missing; not publishing`. When the Developer ID secrets are set, that job signs with them and notarizes the installer instead of the self-signed identity.

The owner sets two secrets once. `MACOS_CERT_P12` is the base64 of the exported `wame` identity, certificate and private key together. `MACOS_CERT_PASSWORD` is the password used for that export.

Create the identity once, on the owner's Mac:

1. Open Certificate Assistant. In Keychain Access it is under the app menu (Keychain Access → Certificate Assistant), not under File; it can also be opened directly with `open "/System/Library/CoreServices/Certificate Assistant.app"`. On recent macOS, Spotlight's "Keychain" may open the Passwords app instead; Keychain Access itself is `/System/Library/CoreServices/Applications/Keychain Access.app`.
2. Create a Certificate: name `wame`, Identity Type Self Signed Root, Certificate Type Code Signing.
3. In Keychain Access → login → My Certificates, open `wame`, then Trust → Code Signing: Always Trust.
4. Check that `security find-identity -v -p codesigning` lists `"wame"`. An untrusted certificate stays hidden from `security find-identity -v`, and `scripts/package.sh` then falls back to ad hoc with a warning.
5. Build once locally with `scripts/package.sh` (the installer lands in `dist/Wame.pkg`). The first signing asks whether `codesign` may use the `wame` key: enter the login password and choose Always Allow. If nobody answers that prompt, signing fails with `errSecInternalComponent`.
6. Export the identity: Keychain Access → login → My Certificates → right-click `wame` → Export, format Personal Information Exchange (`.p12`), with a password. Export from My Certificates so the private key is included; the job signs with the private key.

Then set the secrets and delete the exported file:

```bash
base64 -i wame.p12 | gh secret set MACOS_CERT_P12
gh secret set MACOS_CERT_PASSWORD
rm wame.p12
```

The release job imports that identity into a temporary keychain, trusts it on the runner for the duration of the job, and deletes the keychain when the job ends.
