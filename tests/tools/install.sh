#!/bin/sh
# Exercise the extracted package in a throwaway prefix, including paths with spaces.
set -eu
test "$#" -eq 1
archive=$1
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tar -xzf "$archive" -C "$tmp"
export PREFIX="$tmp/install dir"
cd "$tmp"/java-lsp-*
dest=$PREFIX/bin/java-lsp
for doc in README.md ROADMAP.md docs/PROTOCOL.md docs/COMPATIBILITY.md docs/BENCHMARKS.md tests/README.md; do
    test -s "$doc"
done
test -s editors/neovim/lua/java_lsp.lua
test -s editors/neovim/lua/java_lsp/edits.lua
./install.sh
cmp java-lsp "$dest"
test ! -f "$dest.previous"
if ./install.sh --rollback; then exit 1; fi
# Simulate an existing, older version.
printf '#!/bin/sh\necho "java-lsp old"\n' > "$dest"
cp "$dest" "$tmp/old"
./install.sh
./install.sh
cmp "$dest.previous" "$tmp/old"
./install.sh --rollback
cmp "$dest" "$tmp/old"
./install.sh --rollback
cmp "$dest" java-lsp
printf 'corrupt package' > java-lsp
if ./install.sh; then exit 1; fi
cmp "$dest.previous" "$tmp/old"
"$dest" --version
mv "$dest" "$tmp/moved"
ln -s "$tmp/moved" "$dest"
if ./install.sh --rollback; then exit 1; fi
test -L "$dest"
echo "Install, upgrade, rollback and error recovery passed"
