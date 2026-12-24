#!/usr/bin/env bash
set -euo pipefail

# Packages Molly's browser engine for download: builds and signs it (`MAC_APP_SIGN`, or ad hoc) the
# way install-local.sh does, zips `Molly Browser Engine.app` with ditto, and writes `index.json`
# naming the zip with its size and SHA-256. Host both files side by side, then build Molly with the
# two variables this prints, so Molly downloads the engine on first use and runs only this zip.
#
#   package-molly.sh <out-dir> [index-url]
#
# `index-url` is where index.json will be served (default: a file: URL for a local test).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENGINE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OUT_DIR="${1:?Usage: package-molly.sh <out-dir> [index-url]}"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
INDEX_URL="${2:-file://$OUT_DIR/index.json}"

CEF_BUILD="$(grep -A1 '^name = "cef-dll-sys"$' "$ENGINE_DIR/Cargo.lock" | sed -n 's/^version = ".*+\(.*\)"$/\1/p')"
ENGINE_REVISION="$(sed -n 's/^pub const ENGINE_REVISION: u32 = \([0-9]*\);$/\1/p' "$ENGINE_DIR/../browser-pane/src/installer.rs")"
[[ -n "$CEF_BUILD" && -n "$ENGINE_REVISION" ]] || { echo "CEF build or ENGINE_REVISION not found" >&2; exit 1; }

case "$(uname -m)" in
  arm64) TARGET="macos-arm64" ;;
  x86_64) TARGET="macos-x64" ;;
  *) echo "Unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

bash "$SCRIPT_DIR/install-local.sh" "$WORK/engine"
NAME="Molly-Browser-Engine-$CEF_BUILD.$ENGINE_REVISION-$TARGET.zip"
rm -f "$OUT_DIR/$NAME"
/usr/bin/ditto -c -k --sequesterRsrc --keepParent "$WORK/engine/Molly Browser Engine.app" "$OUT_DIR/$NAME"
# The engine ships Chromium's and CEF's licences and its crates' notices.
LISTING="$(/usr/bin/unzip -l "$OUT_DIR/$NAME")"
for NOTICE in CREDITS.html LICENSE.txt THIRD-PARTY-NOTICES.txt; do
  grep -q "Molly Browser Engine.app/Contents/Resources/$NOTICE\$" <<<"$LISTING" \
    || { echo "$NAME has no Contents/Resources/$NOTICE" >&2; rm -f "$OUT_DIR/$NAME"; exit 1; }
done

SIZE="$(stat -f '%z' "$OUT_DIR/$NAME")"
SHA="$(shasum -a 256 "$OUT_DIR/$NAME" | awk '{print $1}')"
cat > "$OUT_DIR/index.json" <<JSON
{
  "release": {
    "version": "$CEF_BUILD-$ENGINE_REVISION",
    "targets": {
      "$TARGET": { "url": "$NAME", "size": $SIZE, "sha256": "$SHA" }
    }
  }
}
JSON

echo "Packaged: $OUT_DIR/$NAME ($SIZE bytes)"
echo "Build Molly with:"
echo "  MOLLY_BROWSER_ENGINE_SOURCE=$INDEX_URL MOLLY_BROWSER_ENGINE_TRUST=sha256:$SHA"
