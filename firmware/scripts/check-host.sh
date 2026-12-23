#!/usr/bin/env bash
# Host checks for the portable firmware workspace: formatting, lints, tests.
#
# Usage: firmware/scripts/check-host.sh   (from any directory)
set -euo pipefail

FIRMWARE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$FIRMWARE_DIR"

step() { printf '\n==> %s\n' "$*"; }

step "cargo fmt --check (host workspace)"
cargo fmt --all --check

step "rustfmt --check (board crate)"
# rustfmt only needs sources, so the Xtensa-only crate is checked on the host
# too. It follows `mod` declarations from the crate roots.
for board in boards/*/; do
    rustfmt --edition 2024 --check "${board}src/main.rs" "${board}build.rs"
done

step "cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "cargo clippy -p collar-app --lib (as in the fleet image, without self-test)"
# The workspace build above turns the feature on for collar-app's own tests.
cargo clippy -p collar-app --lib --locked -- -D warnings

step "cargo test --workspace"
cargo test --workspace --locked

step "host-sim summary"
cargo run --quiet --locked -p host-sim

step "host-sim e2e --mock (in-process HTTP backend on 127.0.0.1, no Docker)"
# The live variant runs against backend/docker-compose.yml, started with
# DEV_AUTH_ENABLED=true (host-sim signs in through POST /api/v1/auth/dev-session):
#   cargo run -p host-sim -- e2e --backend-url http://localhost:8080
cargo run --quiet --locked -p host-sim -- e2e --mock

step "host-sim vopr --mock (5 curated seeds x 50 wakes, determinism re-run, concurrency smoke)"
# The CI job vopr-e2e runs the same seeds against backend/docker-compose.yml
# (started with DEV_AUTH_ENABLED=true):
#   cargo run -p host-sim -- vopr --backend-url http://localhost:8080 \
#     --seeds 0x5eed0000,0x5eed0001,0x5eed0002,0x5eed0003,0x5eed0004 \
#     --wakes 50 --check-determinism --concurrency-check
cargo run --quiet --locked -p host-sim -- vopr --mock --wakes 50 --check-determinism --concurrency-check

printf '\nAll host checks passed.\n'
