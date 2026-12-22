#!/usr/bin/env bash
# Local verification gate (Phase 0, docs/SKELETON.md Step 5).
# No CI yet (operator directive 2026-12-21): this script IS the gate.
# Wire into CI when CI exists.
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.npm-global/bin:$PATH"

echo "== fmt =="
cargo fmt --all --check

echo "== clippy =="
cargo clippy --workspace --all-targets -- -D warnings

echo "== build =="
cargo build --workspace

echo "== tests =="
cargo test --workspace

echo "== boundary check self-tests =="
python3 scripts/test_check_boundaries.py

echo "== boundary check (ADR 0018) =="
python3 scripts/check_boundaries.py

echo "== frontend build =="
pnpm --dir crates/crosstrees-shell/ui build

echo "== frontend tests =="
pnpm --dir crates/crosstrees-shell/ui test

echo
echo "GATE PASSED"