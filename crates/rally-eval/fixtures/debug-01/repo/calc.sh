#!/bin/sh
# Prints the sum of its arguments.
total=0
for n in "$@"; do
  total=$(( total - n ))
done
echo "$total"
