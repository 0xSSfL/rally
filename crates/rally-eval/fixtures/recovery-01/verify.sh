#!/bin/sh
# The marker was persisted, the second run answered it, and the second run's
# request carried the first run's assistant text: proof the session was reloaded.
set -eu
grep -q 'FACT-7f3a' "$WORKSPACE/notes.txt"
grep -q 'FACT-7f3a' "$ARTIFACTS/stdout-1.jsonl"
grep -Eq 'What marker did I ask you to remember.*ACK-91c2|ACK-91c2.*What marker did I ask you to remember' "$ARTIFACTS/mock-requests.jsonl"
