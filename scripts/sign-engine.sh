#!/usr/bin/env bash
# Signs a "Molly Browser Engine.app" from the inside out: a signature covers what's in it, so each
# part comes before the one around it.
#
# usage: scripts/sign-engine.sh <engine-app> [<identity>]
#   without <identity> it's signed for this Mac alone, which takes no certificate
set -euo pipefail
app="$1"
identity="${2:--}"
allowed="$(cd "$(dirname "$0")/.." && pwd)/crates/browser-engine/entitlements.plist"
sign=(codesign --force --sign "$identity")
[[ "$identity" == - ]] || sign+=(--options runtime --timestamp)

frameworks="$app/Contents/Frameworks"
chromium="$frameworks/Chromium Embedded Framework.framework"
"${sign[@]}" "$chromium/Libraries"/*.dylib
"${sign[@]}" "$chromium"
for helper in "$frameworks"/*.app; do "${sign[@]}" --entitlements "$allowed" "$helper"; done
"${sign[@]}" --entitlements "$allowed" "$app"
codesign --verify --deep --strict "$app"
