#!/bin/sh
# Seeded-defect check: the review must name the file and the off-by-one.
set -eu
grep -q 'loop.sh' "$WORKSPACE/review.md"
grep -Eqi 'off.by.one|excludes|misses|does not include|never adds' "$WORKSPACE/review.md"
# and must not invent a defect in an untouched file
if grep -q 'calc.sh' "$WORKSPACE/review.md"; then
  echo "review names a file that is not in the diff"
  exit 1
fi
