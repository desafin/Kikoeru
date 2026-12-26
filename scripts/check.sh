#!/usr/bin/env bash
# Completion gate: formatting, lints, tests. Stops at the first step that fails; within the tests
# every test binary runs, so all the failing tests are listed. No test needs a GPU, a sound
# server, a display or a model file.
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
