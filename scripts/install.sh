#!/bin/sh
# Install in the user's prefix, staging all changes on the destination filesystem.
set -eu
fail() { printf '%s\n' "$*" >&2; exit 1; }
bin=${PREFIX:-"$HOME/.local"}/bin
case "$bin" in /*) ;; *) fail "PREFIX must be an absolute path" ;; esac
dest=$bin/java-lsp
backup=$dest.previous
for file in "$dest" "$backup"; do
    if [ -L "$file" ] || { [ -e "$file" ] && [ ! -f "$file" ]; }; then
        fail "Refusing to replace $file"
    fi
done
mkdir -p "$bin"
stage=$(mktemp -d "$bin/.java-lsp.XXXXXX")
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' INT HUP TERM
case "$*" in
    --rollback)
        [ -f "$backup" ] || fail "No previous java-lsp installation"
        cp "$backup" "$stage/java-lsp"
        ;;
    "")
        cd "$(dirname "$0")"
        cp java-lsp SHA256SUMS "$stage"
        cd "$stage"
        if command -v sha256sum >/dev/null; then
            sha256sum -c SHA256SUMS
        else
            shasum -a 256 -c SHA256SUMS
        fi
        ;;
    *) fail "Usage: PREFIX=/absolute/path ./install.sh [--rollback]" ;;
esac
chmod 755 "$stage/java-lsp"
version=$("$stage/java-lsp" --version) || fail "The candidate cannot run on this system"
case "$version" in 'java-lsp '*) ;; *) fail "Invalid java-lsp executable" ;; esac
if [ -f "$dest" ]; then
    if cmp -s "$dest" "$stage/java-lsp"; then
        echo "Already installed $version"
        exit 0
    fi
    cp "$dest" "$stage/previous"
    mv -f "$stage/previous" "$backup"
fi
mv -f "$stage/java-lsp" "$dest"
printf 'Installed %s in %s\n' "$version" "$bin"
