#!/usr/bin/env bash
# Four gate commands, in order (quickstart.md, research.md R21).
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check bans
