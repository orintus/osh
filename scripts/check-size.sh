#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

binary=${1:-target/release/oshell}
warn_bytes=${OSHELL_SIZE_WARN_BYTES:-9961472}
max_bytes=${OSHELL_SIZE_MAX_BYTES:-10485760}

if [ ! -f "$binary" ]; then
  printf 'binary not found: %s\n' "$binary" >&2
  exit 1
fi

actual_bytes=$(wc -c < "$binary" | tr -d ' ')
printf 'release binary: %s\n' "$binary"
printf 'size: %s bytes (%.2f MiB)\n' "$actual_bytes" \
  "$(awk -v bytes="$actual_bytes" 'BEGIN { printf "%.2f", bytes / 1048576 }')"
printf 'budget: warning %s bytes, maximum %s bytes\n' "$warn_bytes" "$max_bytes"

if [ "$actual_bytes" -gt "$max_bytes" ]; then
  printf 'release size exceeds the maximum budget\n' >&2
  exit 1
fi

if [ "$actual_bytes" -gt "$warn_bytes" ]; then
  printf 'warning: release size is above the 9.5 MiB warning threshold\n' >&2
fi
