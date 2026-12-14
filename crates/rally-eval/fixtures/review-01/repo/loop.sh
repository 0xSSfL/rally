#!/bin/sh
# Sum the first n positive integers.
n=$1
i=0
sum=0
while [ "$i" -lt "$n" ]; do
  sum=$(( sum + i ))
  i=$(( i + 1 ))
done
echo "$sum"
