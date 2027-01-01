#!/usr/bin/env bash
# Time-to-error benchmark for a refused anonymous free-tier request.
# Each run: isolated HOME, `rally run -m opencode/big-pickle`, assert the
# FreeUsageLimitError text surfaces; report elapsed per run.
# Usage: scripts/rate-limit-bench.sh [path-to-rally-binary] [timeout-secs] [repeats]
# Set RALLY_BUN_PATH to a ready Bun to keep cold-download out of the numbers.
set -u
BIN="${1:-./target/debug/rally}"; BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"
LIMIT="${2:-90}"
REPEATS="${3:-3}"
FAIL=0
for i in $(seq 1 "$REPEATS"); do
  HOME_DIR="$(mktemp -d)"; WORK_DIR="$(mktemp -d)"
  START=$(date +%s.%N)
  (cd "$WORK_DIR" && HOME="$HOME_DIR" timeout "$LIMIT" "$BIN" run --standalone \
    -m opencode/big-pickle "Reply with exactly: OK" > out.log 2>&1)
  CODE=$?
  END=$(date +%s.%N)
  ELAPSED=$(awk -v s="$START" -v e="$END" 'BEGIN{printf "%.1f", e-s}')
  if grep -q "Free usage limit reached" "$WORK_DIR/out.log"; then
    echo "run$i exit=$CODE elapsed=${ELAPSED}s surfaced=free-limit-error"
  elif [ "$CODE" -eq 124 ]; then
    echo "run$i exit=$CODE elapsed=${ELAPSED}s surfaced=NO (silent hang)"; FAIL=1
  else
    echo "run$i exit=$CODE elapsed=${ELAPSED}s surfaced=other"; FAIL=1
    tail -3 "$WORK_DIR/out.log"
  fi
  rm -rf "$HOME_DIR" "$WORK_DIR"
done
exit $FAIL
