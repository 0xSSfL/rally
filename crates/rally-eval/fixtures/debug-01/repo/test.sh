#!/bin/sh
got=$(sh calc.sh 1 2 3)
[ "$got" = "6" ] || { echo "expected 6, got $got"; exit 1; }
echo ok
