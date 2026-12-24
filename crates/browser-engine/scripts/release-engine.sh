#!/usr/bin/env bash
set -euo pipefail

# Prepares a browser engine release for the public GitHub repo ChloeVPin/Molly-releases: packages
# the engine with package-molly.sh for the release tag `browser-engine-<version>`, then prints the
# files to upload, the `gh release create` command that publishes them, and the two values to build
# Molly with. It uploads nothing and runs no gh command. The two values also go to
# `<out-dir>/engine.env`, which `scripts/package-app.sh --engine-env` sources and checks against
# the published release.
#
#   release-engine.sh <out-dir>           package, then print
#   release-engine.sh --reuse <out-dir>   skip packaging: check and print the package already in <out-dir>

REPO="ChloeVPin/Molly-releases"
REUSE=0
if [[ "${1:-}" == "--reuse" ]]; then
  REUSE=1
  shift
fi
OUT_DIR="${1:?Usage: release-engine.sh [--reuse] <out-dir>}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENGINE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CEF_BUILD="$(grep -A1 '^name = "cef-dll-sys"$' "$ENGINE_DIR/Cargo.lock" | sed -n 's/^version = ".*+\(.*\)"$/\1/p')"
ENGINE_REVISION="$(sed -n 's/^pub const ENGINE_REVISION: u32 = \([0-9]*\);$/\1/p' "$ENGINE_DIR/../browser-pane/src/installer.rs")"
[[ -n "$CEF_BUILD" && -n "$ENGINE_REVISION" ]] || { echo "CEF build or ENGINE_REVISION not found" >&2; exit 1; }
VERSION="$CEF_BUILD.$ENGINE_REVISION"
TAG="browser-engine-$VERSION"
INDEX_URL="https://github.com/$REPO/releases/download/$TAG/index.json"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
# A run that fails leaves no values behind to build with.
rm -f "$OUT_DIR/engine.env"
if [[ "$REUSE" == 0 ]]; then
  bash "$SCRIPT_DIR/package-molly.sh" "$OUT_DIR" "$INDEX_URL"
fi

# The package must be this version's, and its zip the one its index names.
INDEX="$OUT_DIR/index.json"
[[ -f "$INDEX" ]] || { echo "No index.json in $OUT_DIR" >&2; exit 1; }
field() { sed -n "s/.*\"$1\": *\"\{0,1\}\([^\",}]*\)\"\{0,1\}.*/\1/p" "$INDEX" | head -n 1; }
INDEX_VERSION="$(field version)"
ZIP_NAME="$(field url)"
ZIP_SIZE="$(field size)"
SHA="$(field sha256)"
[[ "$INDEX_VERSION" == "$CEF_BUILD-$ENGINE_REVISION" ]] || {
  echo "index.json is for $INDEX_VERSION, not $CEF_BUILD-$ENGINE_REVISION: package again" >&2
  exit 1
}
[[ "$ZIP_NAME" != */* && -f "$OUT_DIR/$ZIP_NAME" ]] || { echo "The zip index.json names isn't beside it: $ZIP_NAME" >&2; exit 1; }
[[ "$(stat -f '%z' "$OUT_DIR/$ZIP_NAME")" == "$ZIP_SIZE" ]] || { echo "$ZIP_NAME isn't $ZIP_SIZE bytes" >&2; exit 1; }
[[ "$SHA" =~ ^[0-9a-f]{64}$ && "$(shasum -a 256 "$OUT_DIR/$ZIP_NAME" | awk '{print $1}')" == "$SHA" ]] || {
  echo "$ZIP_NAME doesn't match the SHA-256 in index.json" >&2
  exit 1
}

cat > "$OUT_DIR/engine.env" <<ENV
export MOLLY_BROWSER_ENGINE_SOURCE=$INDEX_URL
export MOLLY_BROWSER_ENGINE_TRUST=sha256:$SHA
ENV

cat <<OUT

Upload to $REPO, release $TAG:
  $OUT_DIR/index.json
  $OUT_DIR/$ZIP_NAME

Publish with (not run):
  gh release create $TAG -R $REPO --latest=false --title "Browser engine $VERSION" --notes "Molly's browser engine, $VERSION." "$OUT_DIR/index.json" "$OUT_DIR/$ZIP_NAME"

Build Molly with (also in $OUT_DIR/engine.env):
  MOLLY_BROWSER_ENGINE_SOURCE=$INDEX_URL
  MOLLY_BROWSER_ENGINE_TRUST=sha256:$SHA

Once the release is published, package Molly against it (it checks the published files first):
  scripts/package-app.sh --engine-env $OUT_DIR/engine.env <out-dir>
OUT
