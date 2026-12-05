#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

acceptance_root=$(mktemp -d "${TMPDIR:-/tmp}/osh-acceptance.XXXXXX")

cleanup() {
  if [ "${OSH_ACCEPTANCE_KEEP:-0}" = "1" ]; then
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
cargo build --release -p osh-cli --bin osh
./scripts/check-size.sh
expected_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

printf '%s\n' '== six-scenario acceptance and resource stress =='
iteration=1
while [ "$iteration" -le 10 ]; do
  install_dir="$acceptance_root/install-$iteration"
  osh_binary="$install_dir/osh"

  printf 'acceptance iteration %s/10\n' "$iteration"
  OSH_INSTALL_DIR="$install_dir" OSH_SKIP_BUILD=1 \
    ./scripts/install-local.sh >/dev/null

  version=$("$osh_binary" --version)
  case "$version" in
    *"$expected_version"*) ;;
    *)
      printf 'unexpected version output:\n%s\n' "$version" >&2
      exit 1
      ;;
  esac

  doctor=$("$osh_binary" doctor)
  case "$doctor" in
    *"status: ok"*) ;;
    *)
      printf 'doctor failed:\n%s\n' "$doctor" >&2
      exit 1
      ;;
  esac

  OSH_ACCEPTANCE_BIN="$osh_binary" \
    cargo test -p osh-cli --test human_alpha_acceptance --quiet -- \
      --ignored --test-threads=1 --nocapture

  OSH_ACCEPTANCE_BIN="$osh_binary" \
    cargo test -p osh-cli --test protocol_v2 --quiet -- \
      --test-threads=1 --nocapture

  OSH_ACCEPTANCE_BIN="$osh_binary" \
    cargo test -p osh-cli --test mcp --quiet -- \
      --test-threads=1 --nocapture

  iteration=$((iteration + 1))
done

printf '%s\n' 'Acceptance completed: quality gates, lifecycle/protocol/MCP conformance, 6 scenarios x 10, and 100-command stress.'
