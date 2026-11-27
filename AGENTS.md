# AGENTS.md

Instructions for any AI coding agent working in this repository.

## Mandatory tooling

The following tools are **REQUIRED** for their respective task types. Do not skip them in favor of ad hoc methods when they apply.

1. **codebase-memory MCP** — required first step for structural code exploration: finding functions/classes, tracing callers/call chains, understanding architecture, or making any claim about what does/doesn't call what. Index the repo first if not yet indexed. Verify coverage before trusting an exhaustive/negative claim.
2. **Serena MCP** — required for symbol-level navigation and editing (find symbol, find references, rename, replace symbol body, insert relative to a symbol). Load Serena's initial instructions/onboarding before starting a coding task.
3. **zvec-grep** — required for semantic/conceptual code search (this repo has a zvec-grep index under `.zvec-grep/`) before falling back to literal grep.
4. **ripgrep (`rg`)** — required for all literal/text/pattern search across code and non-code files. Do not use plain `grep`.
5. **rtk** — required proxy for routine shell/git operations to minimize token overhead.
6. **context7 (`ctx7`)** — required before answering any question about a library/SDK/CLI used here, including API syntax, config, or migration.

Fall back to plain `Read`/`Bash` only for tasks none of the above cover (e.g. reading data files).

## Priority order

1. Architecture/structure questions → codebase-memory.
2. Locate/edit a specific symbol → Serena.
3. Conceptual search → zvec-grep.
4. Literal search → ripgrep.
5. Shell/git → rtk.
6. Library/API questions → context7.
