# Analyze decisions: wame-tray

| ID | Severity | Summary | Decision | Decided by | Files changed |
|---|---|---|---|---|---|
| E1 | CRITICAL | FR-020 and FR-032 had no automated test (Principle IV) | Custom (A, tightened): `TrayConfig` with pinned values, and the main.rs scan asserts it is used and no window is created | fable (on the owner's behalf) | tasks.md (T014, T015, T016), plan.md (FR→test map, structure), data-model.md (TrayConfig) |
| E2 | HIGH | T014 and T015 duplicated T017–T019 | A: narrow T014/T015 to status and Quit; T017–T019 each add their transitions and main.rs wiring | fable (on the owner's behalf) | tasks.md (T014, T015, T017, T018, file map) |
| E3 | MEDIUM | T016's word scan for chats/search was brittle | A: an exact `Job::args` whitelist test in T013 | orchestrator | tasks.md (T013, T016) |
| E4 | MEDIUM | The FR-011 comparison source was undefined | A: compare keys with `serde_json::to_value(SyncStatus{..})` | orchestrator | tasks.md (T007) |
| E5 | MEDIUM | SC-001 and SC-002 were manual only | A: a structural proxy in T014 (transitions return jobs, never run them); timing confirmed in T022 | orchestrator | tasks.md (T014) |
| E6 | LOW | T008's setup was unclear | A: create the app dir and hold `index.lock` there | orchestrator | tasks.md (T008) |

Recheck (2026-11-28): no new findings after the fixes were applied. The ready check accepts `source:
"fable"` alongside `"human"`, because the owner sent every owner decision to Fable for this run.
