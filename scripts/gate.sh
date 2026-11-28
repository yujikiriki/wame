#!/usr/bin/env bash
# Four gate commands, in order (specs/002-wame-tray quickstart §1, FR-004, FR-005).
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check bans licenses
