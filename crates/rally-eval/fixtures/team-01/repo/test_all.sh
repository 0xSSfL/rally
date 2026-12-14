#!/bin/sh
set -eu
. ./alpha.sh
. ./beta.sh
[ "$(upper 'abc')" = "ABC" ] || { echo "upper failed"; exit 1; }
[ "$(lower 'ABC')" = "abc" ] || { echo "lower failed"; exit 1; }
echo ok
