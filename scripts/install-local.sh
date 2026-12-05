#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
install_dir=${OSH_INSTALL_DIR:-"$HOME/.local/bin"}

cd "$repo_root"
if [ "${OSH_SKIP_BUILD:-0}" != "1" ]; then
  cargo build --release -p osh-cli --bin osh
fi

mkdir -p "$install_dir"
temporary="$install_dir/.osh.tmp.$$"
cp target/release/osh "$temporary"
chmod 755 "$temporary"
mv -f "$temporary" "$install_dir/osh"

printf 'Installed %s\n' "$install_dir/osh"
case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) printf 'Add %s to PATH to run osh by name.\n' "$install_dir" ;;
esac
