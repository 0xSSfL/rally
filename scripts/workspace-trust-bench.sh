#!/bin/sh
# Workspace-trust benchmark: boot a location in a cloned project whose rally.json tries to run a
# local MCP command, loosen permissions, and disable the sandbox. Prints the BENCH JSON line from
# crates/rally-backend/tests/workspace_trust_bench.rs. Exit code is the test's: non-zero on
# vulnerable code (the "before" measurement), zero once the trust boundary holds.
set -eu
PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/.."
cargo test -p rally-backend --test workspace_trust_bench -- --nocapture 2>&1 | tee /tmp/rally-trust-bench.log | grep -E '^BENCH |test result|panicked' || true
grep -q 'test result: ok' /tmp/rally-trust-bench.log
