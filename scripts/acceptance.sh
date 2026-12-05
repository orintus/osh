#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

acceptance_root=$(mktemp -d "${TMPDIR:-/tmp}/oshell-acceptance.XXXXXX")

cleanup() {
  if [ "${OSHELL_ACCEPTANCE_KEEP:-0}" = "1" ]; then
    printf 'Acceptance artifacts retained at %s\n' "$acceptance_root"
  else
    rm -rf -- "$acceptance_root"
  fi
}
trap cleanup EXIT HUP INT TERM

printf '%s\n' '== quality gates =='
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --quiet
cargo build --release -p oshell-cli --bin oshell
./scripts/check-size.sh
expected_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

printf '%s\n' '== six-scenario acceptance and resource stress =='
iteration=1
while [ "$iteration" -le 10 ]; do
  install_dir="$acceptance_root/install-$iteration"
  oshell_binary="$install_dir/oshell"

  printf 'acceptance iteration %s/10\n' "$iteration"
  OSHELL_INSTALL_DIR="$install_dir" OSHELL_SKIP_BUILD=1 \
    ./scripts/install-local.sh >/dev/null

  version=$("$oshell_binary" --version)
  case "$version" in
    *"$expected_version"*) ;;
    *)
      printf 'unexpected version output:\n%s\n' "$version" >&2
      exit 1
      ;;
  esac

  doctor=$("$oshell_binary" doctor)
  case "$doctor" in
    *"status: ok"*) ;;
    *)
      printf 'doctor failed:\n%s\n' "$doctor" >&2
      exit 1
      ;;
  esac

  OSHELL_ACCEPTANCE_BIN="$oshell_binary" \
    cargo test -p oshell-cli --test human_alpha_acceptance --quiet -- \
      --ignored --test-threads=1 --nocapture

  OSHELL_ACCEPTANCE_BIN="$oshell_binary" \
    cargo test -p oshell-cli --test protocol_v2 --quiet -- \
      --test-threads=1 --nocapture

  OSHELL_ACCEPTANCE_BIN="$oshell_binary" \
    cargo test -p oshell-cli --test mcp --quiet -- \
      --test-threads=1 --nocapture

  iteration=$((iteration + 1))
done

printf '%s\n' 'Acceptance completed: quality gates, lifecycle/protocol/MCP conformance, 6 scenarios x 10, and 100-command stress.'
