#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

cargo build -q -p oshell-cli --bin oshell

iteration=1
while [ "$iteration" -le 100 ]; do
  target/debug/oshell -c 'true'
  iteration=$((iteration + 1))
done

printf 'completed 100 sequential command executions\n'
