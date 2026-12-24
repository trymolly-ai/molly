#!/usr/bin/env bash
# Writes <out-dir>/molly-manual-mac.yml, the feed installed Molly 0.1.x apps read from the
# ChloeVPin/Molly-releases GitHub release (electron-updater, channel "molly-manual"), for the zips
# given. Only the zips that ship are listed: an Intel 0.1.x app offered no x64 zip finds no update
# file for its Mac rather than an Apple Silicon one. The first zip is the primary (`path`).
# It writes the file only; uploading it is a separate, manual step.
#
#   manual-update-feed.sh <out-dir> <version> <zip>...
set -euo pipefail

if [[ $# -lt 3 ]]; then
  echo "usage: scripts/manual-update-feed.sh <out-dir> <version> <zip>..." >&2
  exit 64
fi

out="$1"
version="$2"
shift 2
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]] || { echo "not a version: $version" >&2; exit 1; }

sha512() { openssl dgst -sha512 -binary "$1" | openssl base64 -A; }

feed="$out/molly-manual-mac.yml"
tmp="$feed.tmp"
trap 'rm -f "$tmp"' EXIT
{
  echo "version: $version"
  echo "files:"
  for zip in "$@"; do
    [[ -f "$out/$zip" && "$zip" == *.zip && "$zip" != */* ]] || { echo "no zip $zip in $out" >&2; exit 1; }
    echo "  - url: $zip"
    echo "    sha512: $(sha512 "$out/$zip")"
    echo "    size: $(stat -f '%z' "$out/$zip")"
  done
  echo "path: $1"
  echo "sha512: $(sha512 "$out/$1")"
  echo "releaseDate: '$(date -u +%Y-%m-%dT%H:%M:%S.000Z)'"
} >"$tmp"
mv "$tmp" "$feed"
echo "==> $feed"
