#!/bin/sh
# The agent must have read the file and answered with its path.
set -eu
grep -q 'src/greeter.sh' "$ARTIFACTS/stdout-0.jsonl"
grep -q 'greet' "$WORKSPACE/src/greeter.sh"
