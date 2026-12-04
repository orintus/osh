#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

for iteration in $(seq 1 10); do
  printf 'acceptance iteration %s/10\n' "$iteration"
  RUST_TEST_THREADS=1 cargo test --workspace --quiet
done

cargo build --release -p oshell-cli --bin oshell
target/release/oshell doctor
