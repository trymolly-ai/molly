#!/usr/bin/env bash
# Builds the program that holds Chromium for Molly's in-app browser, for the machine this runs on, and
# puts it in <out-dir> as "Molly Browser Engine" ("Molly Browser Engine.app" on a Mac).
# Needs Rust, CMake and Ninja, and on Windows Visual Studio's build tools and Git's own bash.
#
# usage: scripts/build-engine.sh [--test] [<out-dir>]
#   --test   then runs the engine's tests, which drive the built one as Molly does
#   without <out-dir> it goes where a Molly from `cargo run` looks for it
#
# Chromium comes as the Chromium Embedded Framework (CEF), from the builds its makers publish. The
# archive must have the SHA-256 written here. A new CEF needs a new `cef` in the engine's Cargo.toml
# and these three things changed together.
set -euo pipefail
die() { echo "build-engine: $*" >&2; exit 1; }

test=0
if [[ "${1:-}" == --test ]]; then test=1; shift; fi

root="$(cd "$(dirname "$0")/.." && pwd)"
crate="$root/crates/browser-engine"
cef_version=156.0.26
cef_build="$cef_version+g8ea0c73+chromium-156.0.8078.88"
case "$(uname -s) $(uname -m)" in
  "Darwin arm64") platform=macosarm64 sha=6d7936cdd55ef30cf351a6358b2d922becefe87b25a8a8870a2b9ff5af2d39f6 ;;
  "Darwin x86_64") platform=macosx64 sha=28b343526664cacb8d855891ce112c62437684b4d9cbdc55fb5a6d7e5eac18fb ;;
  "Linux x86_64") platform=linux64 sha=600ac0b8f37cb953f884e7c89998a6c200d24959aa74820ad431b61d5ebcf360 ;;
  "Linux aarch64") platform=linuxarm64 sha=aa652f6c583214114b8aed209313f2a81ade8b4f92d30681768d0f1f8332e0e3 ;;
  MINGW*" x86_64" | MSYS*" x86_64") platform=windows64 sha=2b0aa070793a6bb858b737f5edf9cb01a3ef7b9adcad5efe1e08affaf250f809 ;;
  *) die "there's no engine for $(uname -s) $(uname -m)" ;;
esac
grep -q "^version = \".*+$cef_version\"$" "$crate/Cargo.lock" || die "the engine's Cargo.lock wants another CEF than $cef_version"

case $platform in
  macos*) state="$HOME/Library/Application Support" name="Molly Browser Engine.app" ;;
  linux*) state="${XDG_STATE_HOME:-$HOME/.local/state}" name="Molly Browser Engine" ;;
  windows*) state="$(cygpath "$LOCALAPPDATA")" name="Molly Browser Engine" ;;
esac
out="${1:-$state/com.chloevpin.molly/browser-engine}"

target="${CARGO_TARGET_DIR:-$crate/target}"
mkdir -p "$out" "$target"
target="$(cd "$target" && pwd)"
app="$(cd "$out" && pwd)/$name"
# Cargo is a Windows program there, and reads only Windows's kind of path.
[[ $platform != windows* ]] || target="$(cygpath -m "$target")" app="$(cygpath -m "$app")"

# CEF, laid out the way its Rust crate reads it. A folder that's there was checked and is whole.
cef="$target/cef/$cef_version-$platform"
if [[ ! -d "$cef" ]]; then
  archive="cef_binary_${cef_build}_${platform}_minimal.tar.bz2"
  work="$target/cef/unfinished"
  rm -rf "$work"
  mkdir -p "$work/cef"
  echo "==> Downloading Chromium (CEF $cef_version)"
  curl -fsSL --retry 6 --retry-all-errors "https://cef-builds.spotifycdn.com/${archive//+/%2B}" -o "$work/archive" || die "couldn't download $archive"
  if command -v sha256sum >/dev/null; then got="$(sha256sum <"$work/archive")"; else got="$(shasum -a 256 <"$work/archive")"; fi
  [[ "${got%% *}" == "$sha" ]] || die "$archive isn't the file this script names: its SHA-256 is ${got%% *}"
  tar -xjf - -C "$work/cef" --strip-components 1 <"$work/archive"
  mv "$work/cef/Release"/* "$work/cef/"
  [[ $platform == macos* ]] || mv "$work/cef/Resources"/* "$work/cef/"
  printf '{"type":"minimal","name":"%s","sha1":""}\n' "$archive" >"$work/cef/archive.json"
  mv "$work/cef" "$cef"
  rm -rf "$work"
fi

echo "==> Building the engine"
export CEF_PATH="$cef"
engine_cargo() { (cd "$crate" && CARGO_TARGET_DIR="$target" cargo "$@" --locked); }

rm -rf "$app"
credits="$app"
case $platform in
  linux*)
    engine_cargo build --release --bins
    mkdir -p "$app"
    cp "$target/release/"molly-browser-engine{,-helper} "$cef"/{*.so,*.so.1,*.bin,*.pak,*.dat,*.json} "$app/"
    rm "$app/archive.json"
    cp -R "$cef/locales" "$app/"
    strip --strip-unneeded "$app"/*.so "$app"/*.so.1
    ;;
  windows*)
    triple=x86_64-pc-windows-msvc
    engine_cargo build --release --lib --target $triple
    mkdir -p "$app"
    cp "$target/$triple/release/molly_browser_engine.dll" "$app/molly-browser-engine.dll"
    cp "$cef"/{*.dll,*.bin,*.pak,*.dat,*.json} "$app/"
    rm "$app/archive.json"
    cp -R "$cef/locales" "$app/"
    # CEF's own program makes the sandbox and then loads the DLL that has its name.
    program="$app/molly-browser-engine.exe"
    cp "$cef/bootstrap.exe" "$program"
    # It has 1 MB of stack, and Chromium's first thread is made for 8. The number is 72 bytes into the
    # header's second part, which starts 24 bytes after the place that byte 60 names.
    at() { od -An -tu"$2" -j "$1" -N "$2" "$program" | tr -d ' '; }
    header=$(($(at 60 4) + 24))
    [[ $(at $header 2) == 523 && $(at $((header + 72)) 8) == 1048576 ]] || die "bootstrap.exe isn't laid out as expected"
    printf '\0\0\200\0' | dd of="$program" bs=1 seek=$((header + 72)) conv=notrunc status=none
    [[ $(at $((header + 72)) 8) == 8388608 ]] || die "couldn't give the engine its stack"
    ;;
  macos*)
    export MACOSX_DEPLOYMENT_TARGET=13.0
    engine_cargo build --release --bins
    revision="$(sed -n 's/^pub const ENGINE_REVISION: u32 = \([0-9]*\);$/\1/p' "$root/crates/browser-shared/src/lib.rs")"
    [[ -n "$revision" ]] || die "no ENGINE_REVISION in crates/browser-shared/src/lib.rs"
    # bundle <app> <program> <name> <identifier> [<more of its Info.plist>]
    bundle() {
      mkdir -p "$1/Contents/MacOS"
      cp "$2" "$1/Contents/MacOS/$3"
      cat >"$1/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>$3</string>
  <key>CFBundleIdentifier</key><string>$4</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>$3</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$cef_version.$revision</string>
  <key>CFBundleVersion</key><string>$cef_version.$revision</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>${5:-}
</dict>
</plist>
PLIST
      plutil -lint -s "$1/Contents/Info.plist"
    }
    id=com.chloevpin.molly.browser-engine
    bundle "$app" "$target/release/molly-browser-engine" molly-browser-engine $id "
  <key>CFBundleDisplayName</key><string>Molly Browser Engine</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSCameraUsageDescription</key><string>Molly lets websites you allow in the browser use your camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>Molly lets websites you allow in the browser use your microphone.</string>
  <key>NSLocationUsageDescription</key><string>Molly lets websites you allow in the browser know where you are.</string>
  <key>NSLocationWhenInUseUsageDescription</key><string>Molly lets websites you allow in the browser know where you are.</string>"
    mkdir -p "$app/Contents/Frameworks" "$app/Contents/Resources"
    ditto "$cef/Chromium Embedded Framework.framework" "$app/Contents/Frameworks/Chromium Embedded Framework.framework"
    # Chromium picks one of these by its name for each kind of process it starts.
    for kind in "" " (Alerts)" " (GPU)" " (Plugin)" " (Renderer)"; do
      helper="molly-browser-engine Helper$kind"
      end="$(tr -d ' ()' <<<"$kind" | tr '[:upper:]' '[:lower:]')"
      bundle "$app/Contents/Frameworks/$helper.app" "$target/release/molly-browser-engine-helper" "$helper" "$id.helper${end:+.$end}"
    done
    credits="$app/Contents/Resources"
    ;;
esac

echo "==> Writing the engine's credits"
cp "$cef/CREDITS.html" "$credits/CREDITS.html"
cp "$crate/LICENSE-CEF.txt" "$credits/LICENSE.txt"
(cd "$root" && cargo run --quiet --locked -p third-party-notices -- --manifest-path "$crate/Cargo.toml" \
  --target "$(rustc -vV | sed -n 's/^host: //p')" --product "Molly's browser engine" --notice LICENSE \
  --out "$credits/THIRD-PARTY-NOTICES.txt") || die "third-party notices failed"

[[ $platform != macos* ]] || "$root/scripts/sign-engine.sh" "$app"
echo "==> $app"

if [[ $test == 1 ]]; then
  case $platform in
    linux*) export MOLLY_ENGINE="$app/molly-browser-engine" ;;
    windows*) export MOLLY_ENGINE="$app/molly-browser-engine.exe" PATH="$(cygpath "$app"):$PATH" ;;
    macos*) export MOLLY_ENGINE="$app/Contents/MacOS/molly-browser-engine" ;;
  esac
  bad=0
  for round in 1 2 3 4 5 6 7 8 9 10; do
    echo "ROUND $round"
    # As if just installed: a copy at a place of its own, whose content and signature macOS never saw.
    fresh="$(mktemp -d)/Molly Browser Engine.app"
    cp -R "$app" "$fresh"
    echo "$round $RANDOM $(date +%s)" > "$fresh/Contents/Resources/round.txt"
    for helper in "$fresh/Contents/Frameworks"/*.app; do mkdir -p "$helper/Contents/Resources"; echo "$RANDOM $round" > "$helper/Contents/Resources/round.txt"; done
    "$root/scripts/sign-engine.sh" "$fresh"
    export MOLLY_ENGINE="$fresh/Contents/MacOS/molly-browser-engine"
    engine_cargo test --no-fail-fast --test pages || bad=$((bad + 1))
  done
  echo "ROUNDS THAT FAILED: $bad"
  [[ $bad == 0 ]]
fi
