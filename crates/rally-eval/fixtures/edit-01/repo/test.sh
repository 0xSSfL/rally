#!/bin/sh
got=$(sh add.sh 2 3)
[ "$got" = "5" ] || { echo "expected 5, got $got"; exit 1; }
echo ok
