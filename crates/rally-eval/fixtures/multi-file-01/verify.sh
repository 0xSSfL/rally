#!/bin/sh
set -eu
cd "$WORKSPACE"
out=$(sh app.sh)
[ "$out" = "HELLO, WORLD!" ] || { echo "expected HELLO, WORLD!, got: $out"; exit 1; }
