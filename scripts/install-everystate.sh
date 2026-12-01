#!/usr/bin/env bash
# Installs the everystate 0.4.4 release binary into <dir>, checked against its pinned SHA-256,
# and adds <dir> to the GitHub Actions PATH when run there. Used by overview-me's CI and by the
# fv-ci action. Usage: install-everystate.sh <dir>
set -euo pipefail

dir="${1:?usage: install-everystate.sh <dir>}"
version=0.4.4
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) asset=linux-x64; sum=ab35d68842a6a3886d3885227080ecd54101d225e561c01891c6e4b2d6ba5fa0 ;;
  Darwin-arm64) asset=darwin-arm64; sum=c006d0732ae9929e4253eaa4447bf23700da78c82ff3cf6ab8d6aca48a8b727f ;;
  *) echo "no pinned everystate for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
mkdir -p "$dir"
tgz="$(mktemp "${TMPDIR:-/tmp}/everystate.XXXXXX")"
trap 'rm -f "$tgz"' EXIT
# GitHub's release downloads fail now and then: retry before giving up.
curl -fsSL --retry 5 --retry-all-errors --retry-delay 3 -o "$tgz" \
  "https://github.com/mattzcarey/everystate/releases/download/v$version/everystate-$asset.tar.gz"
if command -v sha256sum >/dev/null 2>&1; then
  got="$(sha256sum "$tgz" | cut -d ' ' -f 1)"
else
  got="$(shasum -a 256 "$tgz" | cut -d ' ' -f 1)"
fi
if [ "$got" != "$sum" ]; then
  echo "everystate checksum mismatch: got $got" >&2
  exit 1
fi
tar xzf "$tgz" -C "$dir"
# The release tarball stores the binary without its execute bit.
chmod +x "$dir/everystate"
if [ -n "${GITHUB_PATH:-}" ]; then
  echo "$dir" >>"$GITHUB_PATH"
fi
