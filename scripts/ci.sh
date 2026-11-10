#!/usr/bin/env bash
# KBI continuous integration checks. Run locally before pushing:
#     scripts/ci.sh
# Every step must pass; warnings count as failures (architecture.md section 15, Phase 0).
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; }

step "rustfmt"
cargo fmt --all -- --check

step "build (warnings are errors)"
RUSTFLAGS="-D warnings" cargo build --workspace --all-targets --locked

step "clippy (warnings are errors)"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "tests"
RUSTFLAGS="-D warnings" cargo test --workspace --locked

step "unit file lint"
scripts/lint-units.sh

step "systemd-analyze verify"
scripts/verify-units.sh

step "ADR amendment headers"
python3 scripts/check-adr-headers.py

step "live-host scripts compile"
python3 -m py_compile scripts/live/*.py

printf '\nAll checks passed.\n'
