#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

cargo test -p oshell-cli --test human_alpha_acceptance --quiet -- \
  --ignored --exact --test-threads=1 --nocapture \
  stress_100_mixed_commands_leave_no_resource_growth
