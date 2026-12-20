#!/usr/bin/env bash
# Builds cfx-lua-ls and puts it where the editor runs it from:
# target/dev-server/cfx-lua-ls(.exe). Point VS Code's `cfxLuaLs.server.path` (user
# settings) at that file once; the extension restarts the server whenever this
# script replaces it. A running server holds its file on Windows, which can be
# renamed but not overwritten: the old one is moved aside and removed on a
# later run, once no editor runs it.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -p cfx-lua-ls
exe=cfx-lua-ls
[ -f target/release/cfx-lua-ls.exe ] && exe=cfx-lua-ls.exe
dir=target/dev-server
mkdir -p "$dir"
for old in "$dir"/old-*; do
  [ -e "$old" ] && rm -f "$old" 2>/dev/null || true
done
if [ -f "$dir/$exe" ]; then
  if cmp -s "target/release/$exe" "$dir/$exe"; then
    echo "unchanged: $dir/$exe"
    exit 0
  fi
  mv "$dir/$exe" "$dir/old-$(date +%s)-$exe"
fi
cp "target/release/$exe" "$dir/$exe"
echo "installed: $(cd "$dir" && (pwd -W 2>/dev/null || pwd))/$exe"
