# Analyze decisions: 003-wame-installer

| ID | Severity | Summary | Decision | Decided by | Files changed |
|---|---|---|---|---|---|
| E1 | HIGH | `claude` outside the default PATH leaves Claude Code silently unregistered | A: login-shell lookup in postinstall + conclusion page check/fallback command | owner ("assume the default") | spec.md (FR-007, FR-009, edge cases), contracts/package.md, tasks.md (T006, T007) |
| E2 | MEDIUM | plan.md test file names differ from tasks.md | A: align plan.md (and research.md R13) | orchestrator | plan.md, research.md |
| E3 | MEDIUM | No checks for site style (FR-024) or browser-language default (FR-025) | A: text checks in site.rs | orchestrator | tasks.md (T016), contracts/site.md |
| E4 | MEDIUM | No test for "no system login item in payload" (FR-005) or universal binaries (FR-003) | A: payload assertion (T008), lipo step assertion (T010) | orchestrator | tasks.md |
| E5 | MEDIUM | Tray quit and bootouts invisible to tests under WAME_TEST | A: print `skipped (test): …` lines and assert them | orchestrator | tasks.md (T014), contracts/cli-install-uninstall.md |
| E6 | LOW | Default-identity fallback untested (machine-dependent) | waive | orchestrator | — |
| RE1 | LOW (recheck) | T021 file list is open-ended by design | waive | orchestrator | — |
