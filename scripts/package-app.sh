#!/usr/bin/env bash
# Builds Molly.app and its release files into <out-dir>:
#   Molly-<ver>-Apple-Silicon.dmg, Molly-<ver>-arm64.zip, SHA256SUMS.txt and molly-manual-mac.yml
#   (the update feed installed 0.1.x apps read), plus Molly-<ver>-Intel.dmg and Molly-<ver>-x64.zip
#   when the x86_64-apple-darwin target is installed and an Intel engine is given.
# Signed ad hoc by default; with MAC_APP_SIGN (a Developer ID identity) it signs with the
# hardened runtime, and with notarization credentials it also notarizes and staples each DMG
# (NOTARY_PROFILE, or NOTARY_APPLE_ID + NOTARY_PASSWORD + NOTARY_TEAM_ID). Uploads and
# publishes nothing.
#
# Molly carries the browser engine that scripts/build-engine.sh builds, given with --engine-app and
# --engine-app-x64. --no-browser packs Apple silicon only, without one, for testing.
#
# Preflight, before the release build: --version <x.y.z> (or MOLLY_RELEASE_VERSION) must be
# Cargo.toml's version, `cargo test` must pass, and the release build fails on any warning.
# GitHub's Release workflow does both beside this, on machines of their own: --skip-tests leaves the
# tests out, and --built <dir> packs <dir>/<rust-target>/molly, made by scripts/build-app.sh.
# Each Molly.app carries Contents/Resources/THIRD-PARTY-NOTICES.txt from crates/third-party-notices,
# which fails the build on a crate licence outside its allowlist. Check the result with
# scripts/verify-app.sh <out-dir>.
set -euo pipefail

usage() {
  echo "usage: scripts/package-app.sh [--version <x.y.z>] [--skip-tests] [--built <dir>] (--engine-app <app> [--engine-app-x64 <app>] | --no-browser) <out-dir>" >&2
  exit 64
}
die() { echo "package-app: $*" >&2; exit 1; }

no_browser=0
skip_tests=0
built=""
engine_app=""
engine_app_x64=""
release_version="${MOLLY_RELEASE_VERSION:-}"
out_arg=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-browser) no_browser=1 ;;
    --skip-tests) skip_tests=1 ;;
    --built) [[ $# -ge 2 ]] || usage; built="$2"; shift ;;
    --engine-app) [[ $# -ge 2 ]] || usage; engine_app="$2"; shift ;;
    --engine-app-x64) [[ $# -ge 2 ]] || usage; engine_app_x64="$2"; shift ;;
    --version) [[ $# -ge 2 ]] || usage; release_version="$2"; shift ;;
    --version=*) release_version="${1#--version=}" ;;
    -*) usage ;;
    *) [[ -z "$out_arg" ]] || usage; out_arg="$1" ;;
  esac
  shift
done
[[ -n "$out_arg" ]] || usage

root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(awk -F'"' '/^version = /{print $2; exit}' "$root/Cargo.toml")"
[[ -n "$version" ]] || die "no version in Cargo.toml"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Cargo.toml's version $version isn't a release version (x.y.z)"
if [[ -n "$release_version" && "$release_version" != "$version" ]]; then
  die "this release is $release_version, but Cargo.toml says $version: bump Cargo.toml (and Cargo.lock) first"
fi
echo "==> Packaging Molly $version"

if [[ "$no_browser" == 1 ]]; then
  [[ -z "$engine_app$engine_app_x64" ]] || usage
else
  [[ -n "$engine_app" ]] || die "pass --engine-app with the app scripts/build-engine.sh made, or --no-browser"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# check_engine <engine-app> <arch as lipo prints it>: it's whole, for that Mac and for this Molly.
check_engine() {
  local app="$1" arch="$2" revision version file
  revision="$(sed -n 's/^pub const ENGINE_REVISION: u32 = \([0-9]*\);$/\1/p' "$root/crates/browser-shared/src/lib.rs")"
  version="$(plutil -extract CFBundleVersion raw -o - "$app/Contents/Info.plist")" || die "$app isn't an engine"
  [[ -n "$revision" && "${version##*.}" == "$revision" ]] || die "$app is engine $version, and this Molly needs revision $revision: run scripts/build-engine.sh"
  for file in CREDITS.html LICENSE.txt THIRD-PARTY-NOTICES.txt; do
    [[ -s "$app/Contents/Resources/$file" ]] || die "$app has no $file"
  done
  for file in "MacOS/molly-browser-engine" "Frameworks/Chromium Embedded Framework.framework/Chromium Embedded Framework"; do
    [[ "$(lipo -archs "$app/Contents/$file")" == "$arch" ]] || die "$app isn't for $arch"
  done
}

[[ -z "$engine_app" ]] || check_engine "$engine_app" arm64
if [[ -n "$engine_app_x64" ]]; then
  rustup target list --installed | grep -qx x86_64-apple-darwin || die "install the x86_64-apple-darwin Rust target to package for Intel"
  check_engine "$engine_app_x64" x86_64
fi

mkdir -p "$out_arg"
out="$(cd "$out_arg" && pwd)"

# Preflight: the tests pass on this tree (ignored tests, which use real agents, aren't run).
if [[ "$skip_tests" == 0 ]]; then
  echo "==> Preflight: cargo test"
  (cd "$root" && cargo test --locked --quiet && cargo test --locked --quiet -p third-party-notices) \
    || die "cargo test failed: fix the tests before packaging"
fi

# Write Finder metadata without automating Finder or changing its preferences.
python3 -m venv "$work/dmg-tools"
"$work/dmg-tools/bin/python" -m pip install --disable-pip-version-check --quiet \
  --only-binary=:all: --require-hashes -r "$root/packaging/dmg-requirements.txt"

export MACOSX_DEPLOYMENT_TARGET=13.0 # build-app.sh's too

# The icon: Molly.icon compiled by actool (Xcode 26+), else the ICNS compiled from it before.
icons="$work/icon"
mkdir -p "$icons"
if ! xcrun actool "$root/packaging/Molly.icon" --compile "$icons" --output-format human-readable-text \
  --output-partial-info-plist "$work/icon-info.plist" --app-icon Molly --include-all-app-icons \
  --enable-on-demand-resources NO --development-region en --target-device mac \
  --minimum-deployment-target 13.0 --platform macosx >/dev/null 2>&1 || [[ ! -s "$icons/Molly.icns" ]]; then
  rm -rf "$icons" && mkdir -p "$icons"
  cp "$root/packaging/Molly.icns" "$icons/Molly.icns"
fi

# The desktop volume gets its own engraved disk. Keep it outside Molly.app.
swift "$root/packaging/volume-icon.swift" "$root/packaging/Molly.icon/Assets/molly-m-trimmed.svg" "$work/Volume.iconset"
iconutil -c icns "$work/Volume.iconset" -o "$work/Volume.icns"

# package <rust-target> <dmg-arch-name> <zip-arch-name> [<engine-app>]
package() {
  local target="$1" dmg_arch="$2" zip_arch="$3" engine="${4:-}"
  # The licences first: an unlisted licence fails here, before the long build.
  local notices="$work/notices-$target.txt"
  echo "==> Writing third-party notices for $target"
  (cd "$root" && cargo run --quiet --locked -p third-party-notices -- --target "$target" --product Molly \
    --notice "$root/LICENSE" --notice "$root/crates/LICENSE-opencode-rune" --notice "$root/crates/LICENSE-rune-kit" \
    --notice "$root/crates/LICENSE-rune-taffy" --notice "$root/crates/LICENSE-rune-notify" --notice "$root/packaging/fonts/GeistMono-LICENSE.txt" --out "$notices") || die "third-party notices failed for $target"

  local exe="$built/$target/molly"
  if [[ -z "$built" ]]; then
    "$root/scripts/build-app.sh" "$target" || die "the release build for $target failed or warned"
    exe="$root/target/$target/release/molly"
  fi
  [[ -f "$exe" ]] || die "no molly at $exe"

  local stage="$work/$target"
  local app="$stage/Molly.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  cp "$exe" "$app/Contents/MacOS/molly"
  chmod 755 "$app/Contents/MacOS/molly"
  cp "$icons"/* "$app/Contents/Resources/"
  cp "$notices" "$app/Contents/Resources/THIRD-PARTY-NOTICES.txt"
  cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Molly</string>
  <key>CFBundleExecutable</key><string>molly</string>
  <key>CFBundleIconFile</key><string>Molly</string>
  <key>CFBundleIconName</key><string>Molly</string>
  <key>CFBundleIdentifier</key><string>com.chloevpin.molly</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Molly</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSCameraUsageDescription</key><string>Molly lets websites you allow in the browser use your camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>Molly lets websites you allow in the browser use your microphone.</string>
  <key>NSAppleEventsUsageDescription</key><string>Molly lets commands you run in its Terminal control other apps.</string>
</dict>
</plist>
PLIST
  plutil -lint -s "$app/Contents/Info.plist"
  # Developer ID when MAC_APP_SIGN names one (hardened runtime and a timestamp, as
  # notarization needs), else ad hoc. Notarization follows the DMG when credentials are given.
  local sign="${MAC_APP_SIGN:--}"
  if [[ -n "$engine" ]]; then
    local nested="$app/Contents/Frameworks/Molly Browser Engine.app"
    mkdir -p "$app/Contents/Frameworks"
    ditto "$engine" "$nested"
    plutil -insert MollyBundledBrowserEngine -bool true "$app/Contents/Info.plist"
    "$root/scripts/sign-engine.sh" "$nested" "$sign"
  fi
  if [[ "$sign" == "-" ]]; then
    codesign --force -s - "$app"
  else
    codesign --force --options runtime --timestamp -s "$sign" "$app"
    codesign --verify --strict --verbose=2 "$app"
  fi
  codesign --verify --deep --strict "$app"

  local dmg="$out/Molly-$version-$dmg_arch.dmg" zip="$out/Molly-$version-$zip_arch.zip"
  rm -f "$dmg" "$zip"
  "$work/dmg-tools/bin/python" "$root/packaging/dmg.py" "$app" "$dmg" "$work/Volume.icns"
  ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
  # Notarize the DMG when credentials are given (NOTARY_PROFILE, or NOTARY_APPLE_ID,
  # NOTARY_PASSWORD and NOTARY_TEAM_ID). Without them the build is signed but not notarized.
  if [[ -n "${NOTARY_PROFILE:-}${NOTARY_APPLE_ID:-}" ]]; then
    local notary
    if [[ -n "${NOTARY_PROFILE:-}" ]]; then
      notary=(--keychain-profile "$NOTARY_PROFILE")
    else
      [[ -n "${NOTARY_PASSWORD:-}" && -n "${NOTARY_TEAM_ID:-}" ]] \
        || die "notarizing needs NOTARY_PROFILE, or NOTARY_APPLE_ID, NOTARY_PASSWORD and NOTARY_TEAM_ID"
      notary=(--apple-id "$NOTARY_APPLE_ID" --password "$NOTARY_PASSWORD" --team-id "$NOTARY_TEAM_ID")
    fi
    echo "==> Notarizing $(basename "$dmg")"
    xcrun notarytool submit "$dmg" "${notary[@]}" --wait || die "Apple didn't notarize $(basename "$dmg")"
    xcrun stapler staple "$dmg" || die "couldn't staple the notarization ticket"
    xcrun stapler validate "$dmg" || die "the notarization ticket doesn't check"
  fi
  assets+=("$(basename "$dmg")" "$(basename "$zip")")
}

assets=()
package aarch64-apple-darwin Apple-Silicon arm64 "$engine_app"
[[ -z "$engine_app_x64" ]] || package x86_64-apple-darwin Intel x64 "$engine_app_x64"

(cd "$out" && shasum -a 256 "${assets[@]}" >SHA256SUMS.txt)
# The feed lists only the zips built here, Apple Silicon first.
zips=()
for a in "${assets[@]}"; do [[ "$a" == *.zip ]] && zips+=("$a"); done
bash "$root/scripts/manual-update-feed.sh" "$out" "$version" "${zips[@]}"
echo "==> $out"
(cd "$out" && ls -lh "${assets[@]}" SHA256SUMS.txt molly-manual-mac.yml)
