#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
install_dir=${OSHELL_INSTALL_DIR:-"$HOME/.local/bin"}

cd "$repo_root"
if [ "${OSHELL_SKIP_BUILD:-0}" != "1" ]; then
  cargo build --release -p oshell-cli --bin oshell
fi

mkdir -p "$install_dir"
temporary="$install_dir/.oshell.tmp.$$"
cp target/release/oshell "$temporary"
chmod 755 "$temporary"
mv -f "$temporary" "$install_dir/oshell"

printf 'Installed %s\n' "$install_dir/oshell"
case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) printf 'Add %s to PATH to run oshell by name.\n' "$install_dir" ;;
esac
