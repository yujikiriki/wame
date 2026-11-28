# Escalation log: wame-tray

The owner is away (2026-11-28). They asked for every question that would normally go to them to be
sent to a Fable subagent instead, with each question, its options and the decision recorded here.
Decisions marked `fable` were made on the owner's behalf; the owner can revisit any of them.

| # | Stage | Severity | Question | Options | Decision | Decided by | Reason |
|---|---|---|---|---|---|---|---|
| — | planning | owner | Platforms for the tray | portable / macOS only / port CLI | macOS only | owner | Owner answer, 2026-11-28 |
| — | planning | owner | Monorepo depth | two crates / full four-crate split | two crates | owner | Owner answer, 2026-11-28 |
| E1 | planning | high | Full Disk Access attribution for syncs started by the tray | (a) launch from a terminal in v1, with follow-up beads; (b) minimal .app bundle in v1; (c) other | (a) | fable | An unsigned bundle loses the grant on rebuild too. The README says to launch from a shell, and `launchctl kickstart` is the preferred follow-up. |
| E2 | planning | critical | Constitution bump for the workspace | MINOR 1.1.0 / MAJOR 2.0.0 | MINOR 1.1.0 | fable | Uses Principle V's demonstrated-need clause, keeps the core rule, and adds one bounded exception. Applied 2026-11-28. |
| E3 | planning | medium | Tray icon source | (a) RGBA drawn in code; (b) PNG asset with the png crate | (a) | fable | A template icon uses only the alpha channel, so it can be a pure function with a unit test and no extra dependency. |
| E4 | planning | high | Shape of `status --json` | reuse the MCP `SyncStatus` / a separate mirror struct | reuse | fable | `cli → mcp` is an allowed edge. Add a snapshot test, and keep "not built" distinguishable. |
| C-Q1 | clarify | high | Does doctor from the tray still open the Full Disk Access pane? | A keep / B CLI flag `--no-open` / C suppress plus a menu item | A | fable | R3 already accepts it, and the CLI contract and FR-021's command list stay intact. |
| C-Q2 | clarify | high | Where is the last action's outcome shown? | A second outcome line / B replaces status until refresh / C until menu opened | A | fable | A refresh can never overwrite an unseen failure, and the doctor lines get a fixed place. |
| C-Q3 | clarify | high | Does the tray ever sync on its own? | A click only / B once at launch if stale / C on an interval | A | fable | The launch agent and MCP server already sync, and syncing on click avoids lock contention (R2). |
| C-Q4–Q7 | clarify | medium/low | doctor during sync; refresh during job; count format; time format | — | the recommended option each time | orchestrator | Recorded in spec.md Clarifications. |
| A-E1 | analyze | critical | FR-020 and FR-032 had no automated test (Principle IV) | A: TrayConfig plus scan / B: osascript UI test / custom | custom (A, tightened) | fable | A pure `TrayConfig` with pinned values, plus a main.rs scan that fails if a call is dropped or a window is opened. B is flaky, and the delegate can't run it. |
| A-E2 | analyze | high | Duplicate model work in T014/T015 versus T017–T019 | A: narrow T014/T015 / B: merge | A | fable | Keeps US3–US5 as separate increments with tests. |
| B-1 | implement | blocker | cursor-agent print mode returns "Authentication required" (from T015, 2026-11-28), so no delegate can run | wait for the owner to log in / switch to Codex / implement in-session | **wait for the owner** | orchestrator | Not escalated to Fable. Switching the delegate needs the owner to name it (delegation gate), and the standing rule forbids implementing spec-kit features in-session, so Fable can't authorise either alternative. Every remaining task depends on T015. |
| P-1 | implement | owner | Run T017 in parallel with T016? | keep T017 after T016 / drop the dependency | drop the dependency | owner | Owner answer, 2026-11-28. Disjoint files (`tests/guarantees.rs` vs `model.rs`/`main.rs`); the epic gate runs the guarantee tests after both merge. After T015: T016, T017 and T020 in parallel. |
| CV-1 | converge 1 | low | Unreadable-index text in `wame status`: the contract's READ_FAILED, or the query.rs text that `chats`/`search` use? | follow contracts/cli-status.md / amend both contracts | follow the contract (T025) | orchestrator | The contract outranks the code, and changing a contract is the owner's call. The only cost is that one rare error is worded differently from `chats`/`search`. |
| CV-2 | converge 1 | low | quickstart §4 step 8 can't show "wame not found" from target/release, because the sibling `wame` is found first (FR-022) | fix the step / change lookup | fix the step (copy the tray alone to a scratch dir) | orchestrator | Doc bug in the owner check; FR-022 behaves as specified. |
