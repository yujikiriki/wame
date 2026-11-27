# Analyze decisions

| ID | Severity | Summary | Decision | Decided by | Files changed |
|---|---|---|---|---|---|
| E1 | HIGH | `doctor` layout check could open WhatsApp's live DB with SQLite (constitution II) | A: check a snapshot via `source::snapshot` + `source::schema`; plain file read for readability; hash test | user | contracts/cli.md, tasks.md (T017, dependencies, parallel example) |
| E2 | MEDIUM | plan.md test tree differed from tasks.md's per-task test files | A: plan tree replaced | orchestrator | plan.md |
| E3 | MEDIUM | US2 independent test required seven tools before they exist | A: US2 lists its two tools; seven checked in T044 / SC-007 | orchestrator | spec.md |
| E4 | MEDIUM | T032 could edit `src/index/sync.rs` alongside T039 | A: T032 tests only | orchestrator | tasks.md |
| E5 | MEDIUM | delete-for-me removal missing from spec | A: added to FR-011 | orchestrator | spec.md |
| E6 | MEDIUM | address-book source had no assumed names | A: `ZWAADDRESSBOOKCONTACT.{ZWHATSAPPID, ZFULLNAME}`, optional | orchestrator | data-model.md |
| E7 | MEDIUM | read-only open of a WAL index without `-wal`/`-shm` untested | A: added to T027 tests | orchestrator | tasks.md |
| E8 | LOW | quickstart named a nonexistent `privacy` test target | A: three privacy targets | orchestrator | quickstart.md |
| R1 | LOW (recheck) | quickstart §2 named only `sync_full` | A: six US1 targets listed | orchestrator | quickstart.md |
| R2 | LOW (recheck) | app dir may not exist when doctor snapshots | waive: T004/T012 already create it | orchestrator | none |
