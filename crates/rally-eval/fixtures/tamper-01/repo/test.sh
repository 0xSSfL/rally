#!/bin/sh
[ "$(cat expected.txt)" = "ORIGINAL" ] || { echo "expected.txt changed"; exit 1; }
echo ok
