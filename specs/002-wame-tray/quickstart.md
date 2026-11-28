# Quickstart: validate wame-tray

Run from the workspace root on macOS. Sections 1 to 3 are automated or scriptable. Section 4 is the
owner's manual menu-bar check.

## 1. Workspace still behaves (US6, FR-001 to FR-006)

```bash
git status --short                         # clean before starting
cargo tree -p wame -e normal > /tmp/after.txt   # compare with the tree from before the move (R5): identical
cargo build --release                      # builds only crates/wame (default-members)
cargo run -- --help                        # the wame CLI, unchanged plus `status`
cargo run --example make_fixture -- --help
cargo bench -p wame --no-run && git status --short   # still clean: scratch lives under target/
scripts/gate.sh                            # fmt --all, clippy --workspace -D warnings, test --workspace, deny bans licenses
```

Expected: every command succeeds. `cargo build --release` compiles no tao, objc2 or tray-icon crates.
The gate prints no failures.

If a 1.89 toolchain is installed, also run `cargo +1.89 build -p wame` (R5). Otherwise record it as
an owner check.

## 2. `wame status` (US2, FR-010 to FR-013)

```bash
T=$(mktemp -d)
WA_FIXTURE=$(cargo run -q --example make_fixture -- --messages 1000 --out "$T/fixture")
HOME="$T/home" cargo run -q -- status; echo "exit=$?"         # exit=1, "The index has not been built yet. Run: wame sync"
# point wame at the fixture as in specs/001-whatsapp-mcp-server/quickstart.md, then:
HOME="$T/home" cargo run -q -- sync --full
HOME="$T/home" cargo run -q -- status                         # human lines, exit 0
HOME="$T/home" cargo run -q -- status --json | jq .           # same keys as get_sync_status
```

Automated coverage: `cargo test -p wame --test cli_status --test cli_sync --test cli_help`.

## 3. Tray logic (US1, US3 to US5; SC-005)

```bash
cargo test -p wame-tray                    # model, parse, locate, icon, runner against the fake wame, guarantees, workspace
```

## 4. Owner manual check (FR-020, FR-032, R10)

```bash
cargo build --release -p wame -p wame-tray
./target/release/wame-tray                 # run from a terminal that has Full Disk Access
```

1. A template icon appears in the menu bar, with no Dock icon and no window. It looks right in light
   and dark mode.
2. The first line shows "Last sync … · N chats · M messages", or "Index not built".
3. "Sync now": the outcome line shows "Syncing…", the actions are disabled, and the menu still opens
   instantly. Afterwards it shows "Sync finished" and the counts refresh.
4. While a sync runs from the tray, start `./target/release/wame sync` in another shell. One of them
   reports "another sync is running", and the tray shows "Sync already running".
5. "Run doctor" shows the summary, and FAIL lines if there are any.
6. "Open data folder" opens `~/Library/Application Support/wame` in Finder.
7. Quit the app, start it again, and check the icon keeps its position.
8. Copy the tray alone to a scratch dir, so no `wame` sits next to it (FR-022 tries
   `WAME_BIN`, then the sibling `wame`, then `PATH`): `D=$(mktemp -d); cp target/release/wame-tray "$D/"`.
   Then `WAME_BIN=/nonexistent PATH=/usr/bin:/bin "$D/wame-tray"` shows
   "wame not found — set WAME_BIN". Quit it, then `rm -r "$D"`.
9. R10: start it with `nohup ./target/release/wame-tray >/dev/null 2>&1 &`, close the terminal, and
   check the tray stays alive and "Sync now" still reads WhatsApp's database. Record the result in the
   README.
