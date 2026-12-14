#!/bin/sh
set -eu
grep -q 'RECOVERED' "$ARTIFACTS/stdout-0.jsonl"
grep -q '"exit": 0' "$ARTIFACTS/invocation-0.json"
n=$(grep -c '"scripted":true' "$ARTIFACTS/mock-requests.jsonl" || true)
[ "$n" -ge 2 ] || { echo "expected at least 2 scripted requests, saw $n"; exit 1; }
