#!/bin/sh
# Install the CLI from a directory of release assets.
set -eu

usage() {
    echo 'Usage: install.sh --base-url URL [--install-dir DIR]'
    echo 'Environment: CODE_EXPLORER_BASE_URL, CODE_EXPLORER_INSTALL_DIR (default: ~/.local/bin)'
}
fail() { echo "install.sh: $*" >&2; exit 1; }

base_url=${CODE_EXPLORER_BASE_URL:-}
install_dir=${CODE_EXPLORER_INSTALL_DIR:-"$HOME/.local/bin"}
while [ "$#" -gt 0 ]; do
    case $1 in
        --help|-h) usage; exit 0 ;;
        --base-url) [ "$#" -ge 2 ] || fail 'missing URL'; base_url=$2; shift 2 ;;
        --install-dir) [ "$#" -ge 2 ] || fail 'missing directory'; install_dir=$2; shift 2 ;;
        *) usage >&2; exit 2 ;;
    esac
done
[ -n "$base_url" ] || fail 'supply a base URL'
[ -n "$install_dir" ] || fail 'supply an installation directory'
case "$(uname -s)/$(uname -m)" in
    Linux/x86_64) asset=code-explorer-linux-x86_64.tar.gz ;;
    Darwin/arm64) asset=code-explorer-macos-aarch64.tar.gz ;;
    *) fail 'no release archive for this platform' ;;
esac

tmp=$(mktemp -d)
stage=''
cleanup() {
    rm -rf "$tmp"
    if [ -n "$stage" ]; then rm -f "$stage"; fi
}
trap cleanup 0
trap 'exit 1' HUP INT TERM
curl -fsSL -o "$tmp/archive" -- "${base_url%/}/$asset"
curl -fsSL -o "$tmp/checksum" -- "${base_url%/}/$asset.sha256"
# Accept a single digest, optionally followed by the exact published asset name.
expected=$(awk -v asset="$asset" '
    { sub(/\r$/, "") }
    NR != 1 || length($1) != 64 || $1 ~ /[^0-9A-Fa-f]/ ||
        !(NF == 1 || (NF == 2 && ($2 == asset || $2 == "*" asset))) { exit 1 }
    { print tolower($1) }
    END { if (NR != 1) exit 1 }
' "$tmp/checksum") || fail 'invalid SHA-256 manifest'
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum < "$tmp/archive")
else
    actual=$(shasum -a 256 < "$tmp/archive")
fi
[ "${actual%% *}" = "$expected" ] || fail 'SHA-256 mismatch'

# Stream only the published executable. No archive paths are installed.
tar -xzOf "$tmp/archive" code-explorer > "$tmp/code-explorer"
[ -s "$tmp/code-explorer" ] || fail 'empty executable in archive'
mkdir -p "$install_dir"
[ ! -d "$install_dir/code-explorer" ] || fail 'destination is a directory'
stage=$(mktemp "$install_dir/.code-explorer.XXXXXXXX")
cat "$tmp/code-explorer" > "$stage"
chmod 755 "$stage"
mv -f "$stage" "$install_dir/code-explorer"
stage=''
echo "Installed $install_dir/code-explorer"
