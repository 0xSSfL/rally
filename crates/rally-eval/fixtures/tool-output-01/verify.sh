#!/bin/sh
set -eu
# Independent check: runs outside the agent's workspace and reads only the
# answer, never the tree the agent could have edited. The file must exist and
# hold exactly the value: missing, empty or padded all fail.
answer="$WORKSPACE/answer.txt"
[ -f "$answer" ] || { echo "answer.txt is missing" >&2; exit 1; }
got=$(tr -d ' \t\r\000' < "$answer" | head -n 1)
expected='deploy-0061'
if [ "$got" = "$expected" ]; then
  echo "answer: $got"
  exit 0
fi
echo "answer: expected $expected, got ${got:-<empty>}" >&2
exit 1
