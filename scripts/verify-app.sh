#!/usr/bin/env bash
# Checks what scripts/package-app.sh wrote to <out-dir> before anyone ships it:
#   - SHA256SUMS.txt matches every file it lists, and each DMG verifies and holds Molly.app;
#   - each Molly-<ver>-<arch>.zip, unpacked in a temp dir, holds a Molly.app whose binary is that
#     arch only (lipo), targets macOS 13.0 (otool minos), passes `codesign --verify --deep
#     --strict`, has a lint-clean Info.plist whose CFBundleShortVersionString is Cargo.toml's
#     version, and ships THIRD-PARTY-NOTICES.txt naming the vendored and bundled notices;
#   - bundles marked as shipping the engine include its signed, same-architecture runtime and
#     notices; the native bundle loads a page served only on loopback with a fresh profile;
#   - the zip for this Mac's arch launches with an empty temp RUNE_DIRS_ROOT, opens its window,
#     quits through an Apple Event, exits 0, and leaves no process it started running;
#   - the DMG for this Mac's arch updates the published Molly as its own updater does: a chat and a
#     cookie saved by that one are still there in the new one. This downloads the published DMG.
# Exits non-zero naming every failure. It uploads and publishes nothing.
#
#   scripts/verify-app.sh [--version <x.y.z>] [--no-launch] <out-dir>
set -euo pipefail

usage() {
  echo "usage: scripts/verify-app.sh [--version <x.y.z>] [--no-launch] <out-dir>" >&2
  exit 64
}

root="$(cd "$(dirname "$0")/.." && pwd)"
version=""
launch=1
out=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) [[ $# -ge 2 ]] || usage; version="$2"; shift ;;
    --version=*) version="${1#--version=}" ;;
    --no-launch) launch=0 ;;
    -*) usage ;;
    *) [[ -z "$out" ]] || usage; out="$1" ;;
  esac
  shift
done
[[ -n "$out" && -d "$out" ]] || usage
out="$(cd "$out" && pwd)"
# The published release people update from, and its files' digests on its download page.
published=0.2.2
published_sha() {
  case "$1" in
    Apple-Silicon) echo 64a6487da1b008c977fd49b9c9bb596f9ba4277346ce7099afff5d78bde92c8d ;;
    Intel) echo 4acdb455966203d84b574685046a680057e639a93978a018db6af75dc2be3314 ;;
  esac
}
[[ -n "$version" ]] || version="$(awk -F'"' '/^version = /{print $2; exit}' "$root/Cargo.toml")"
[[ -n "$version" ]] || { echo "verify-app: no version in Cargo.toml" >&2; exit 1; }

# CEF requires the same canonical prefix for both its profile and its cache.
work="$(mktemp -d /private/tmp/molly-verify.XXXXXX)"
mounts=()
launched=""
smoke_server=""
cleanup() {
  if [[ -n "$launched" ]] && kill -0 "$launched" 2>/dev/null; then kill -9 "$launched" 2>/dev/null || true; fi
  if [[ -n "$smoke_server" ]]; then kill "$smoke_server" 2>/dev/null || true; fi
  for m in "${mounts[@]+"${mounts[@]}"}"; do hdiutil detach -quiet -force "$m" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT

failures=()
fail() { echo "  FAIL: $*" >&2; failures+=("$*"); }
pass() { echo "  ok: $*"; }

check_engine() {
  local label="$1" engine="$2" arch="$3"
  local fw="$engine/Contents/Frameworks/Chromium Embedded Framework.framework"
  if codesign --verify --deep --strict "$engine" 2>"$work/codesign.err"; then
    pass "$label: nested engine signature"
  else
    fail "$label: nested engine signature: $(tr '\n' ' ' <"$work/codesign.err")"
  fi
  local exe suffix helper actual
  local binaries=("$engine/Contents/MacOS/molly-browser-engine" "$fw/Chromium Embedded Framework" "$fw/Libraries/libcef_sandbox.dylib")
  for suffix in Helper 'Helper (GPU)' 'Helper (Renderer)' 'Helper (Plugin)' 'Helper (Alerts)'; do
    helper="molly-browser-engine $suffix"
    binaries+=("$engine/Contents/Frameworks/$helper.app/Contents/MacOS/$helper")
  done
  local wrong=()
  for exe in "${binaries[@]}"; do
    actual="$(lipo -archs "$exe" 2>/dev/null || true)"
    [[ "$actual" == "$arch" ]] || wrong+=("$(basename "$exe") (${actual:-missing})")
  done
  if [[ ${#wrong[@]} -eq 0 ]]; then pass "$label: nested engine architecture $arch"; else fail "$label: expected $arch: ${wrong[*]}"; fi
  local file missing=()
  for file in CREDITS.html LICENSE.txt THIRD-PARTY-NOTICES.txt; do
    [[ -s "$engine/Contents/Resources/$file" ]] || missing+=("$file")
  done
  if [[ ${#missing[@]} -eq 0 ]]; then pass "$label: nested engine notices"; else fail "$label: missing engine notices: ${missing[*]}"; fi
}

# check_app <label> <Molly.app> <arch as lipo prints it>
check_app() {
  local label="$1" app="$2" arch="$3"
  local exe="$app/Contents/MacOS/molly" plist="$app/Contents/Info.plist"
  [[ -x "$exe" ]] || { fail "$label: no executable Contents/MacOS/molly"; return; }

  local archs
  archs="$(lipo -archs "$exe" 2>/dev/null || true)"
  if [[ "$archs" == "$arch" ]]; then pass "$label: arch $archs"; else fail "$label: arch is '$archs', expected $arch"; fi

  local minos
  minos="$(otool -arch "$arch" -l "$exe" 2>/dev/null | awk '/LC_BUILD_VERSION/{b=1} b && $1=="minos"{print $2; exit}')"
  if [[ "$minos" == "13.0" ]]; then pass "$label: minos $minos"; else fail "$label: minos is '${minos:-missing}', expected 13.0"; fi

  if codesign --verify --deep --strict "$app" 2>"$work/codesign.err"; then
    pass "$label: signature"
  else
    fail "$label: codesign --verify --deep --strict: $(tr '\n' ' ' <"$work/codesign.err")"
  fi

  if plutil -lint -s "$plist" >/dev/null 2>&1; then pass "$label: Info.plist lint"; else fail "$label: Info.plist doesn't lint"; fi
  local short bundle_version
  short="$(plutil -extract CFBundleShortVersionString raw -o - "$plist" 2>/dev/null || true)"
  bundle_version="$(plutil -extract CFBundleVersion raw -o - "$plist" 2>/dev/null || true)"
  if [[ "$short" == "$version" && "$bundle_version" == "$version" ]]; then
    pass "$label: version $short"
  else
    fail "$label: CFBundleShortVersionString '$short' / CFBundleVersion '$bundle_version', expected $version"
  fi

  local notices="$app/Contents/Resources/THIRD-PARTY-NOTICES.txt" missing=()
  if [[ -s "$notices" ]]; then
    local needle
    for needle in "anomalyco/rune" "alacritty_terminal " "Inter-LICENSE.txt" "GeistMono-LICENSE.txt" \
      "IBMPlexMono-LICENSE.txt" "SIL Open Font License"; do
      grep -qF -- "$needle" "$notices" || missing+=("$needle")
    done
    if [[ ${#missing[@]} -eq 0 ]]; then pass "$label: THIRD-PARTY-NOTICES.txt"; else fail "$label: THIRD-PARTY-NOTICES.txt doesn't name: ${missing[*]}"; fi
  else
    fail "$label: no Contents/Resources/THIRD-PARTY-NOTICES.txt"
  fi

  local engine="$app/Contents/Frameworks/Molly Browser Engine.app"
  if [[ -d "$engine" ]] || [[ "$(plutil -extract MollyBundledBrowserEngine raw -o - "$plist" 2>/dev/null || true)" == true ]]; then
    check_engine "$label" "$engine" "$arch"
  fi
}

# The PIDs whose parent is in the space-separated list, recursively.
descendants() {
  local frontier="$1" all="" next p
  while [[ -n "$frontier" ]]; do
    next=""
    for p in $frontier; do
      next+=" $(pgrep -P "$p" 2>/dev/null | tr '\n' ' ')"
    done
    next="$(echo $next)"
    all+=" $next"
    frontier="$next"
  done
  echo $all
}

# Top-level windows the PID has on screen (no Accessibility permission needed).
window_count() {
  osascript -l JavaScript - "$1" <<'JS' 2>/dev/null || echo 0
ObjC.import('CoreGraphics');
function run(argv) {
  const pid = parseInt(argv[0], 10);
  const list = ObjC.castRefToObject($.CGWindowListCopyWindowInfo(
    $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements, $.kCGNullWindowID));
  let n = 0;
  for (let i = 0; i < list.count; i++) {
    const w = list.objectAtIndex(i);
    if (w.objectForKey('kCGWindowOwnerPID').intValue === pid && w.objectForKey('kCGWindowLayer').intValue === 0) n++;
  }
  return String(n);
}
JS
}

# Asks the app with this PID, and only it, to quit, as the Quit menu item or `tell … to quit` does.
quit_pid() {
  osascript -l JavaScript - "$1" <<'JS' >/dev/null 2>&1
ObjC.import('AppKit');
function run(argv) {
  const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(parseInt(argv[0], 10));
  if (!app || app.isNil()) throw new Error('not running');
  if (!app.terminate) throw new Error('refused');
  return 'ok';
}
JS
}

# Serves the page the browser check loads. The page gives a cookie to a browser without one, and
# $work/asked has the cookies each visit came with. Its port goes in $port.
serve_page() {
  local portfile="$work/browser-port"
  rm -f "$portfile"
  python3 -u - "$work/asked" >"$portfile" 2>"$work/browser-server.log" <<'PY' &
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

class SmokePage(BaseHTTPRequestHandler):
    def do_GET(self):
        cookie = self.headers.get("Cookie")
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        if self.path == "/":
            with open(sys.argv[1], "a") as asked:
                print(cookie or "no cookie", file=asked)
            if not cookie:
                self.send_header("Set-Cookie", "kiln=warm; Max-Age=86400")
        self.end_headers()
        self.wfile.write(b"<title>Molly offline browser smoke</title><p>Local page</p>")

with HTTPServer(("127.0.0.1", 0), SmokePage) as server:
    print(server.server_port)
    server.serve_forever()
PY
  smoke_server=$!
  local i
  # Python looks up this Mac's name first, which can take several seconds.
  for ((i = 0; i < 300; i++)); do
    [[ -s "$portfile" ]] && break
    kill -0 "$smoke_server" 2>/dev/null || break
    sleep 0.1
  done
  [[ -s "$portfile" ]] || return 1
  read -r port <"$portfile"
}

stop_serving() {
  kill "$smoke_server" 2>/dev/null || true
  wait "$smoke_server" 2>/dev/null || true
  smoke_server=""
}

# load_page <label> <Molly.app> <data folder>: the app's own browser check, on the page above.
load_page() {
  local label="$1" app="$2" dirs="$3" log="$work/browser.log" pid code=0
  # GitHub's Intel Macs are virtual ones without graphics, where Chromium can only draw without them.
  local gpu=on
  if ! system_profiler SPDisplaysDataType 2>/dev/null | grep -q Metal; then
    gpu=off
    echo "  note: this Mac has no Metal graphics, so the browser is tried without"
  fi
  RUNE_DIRS_ROOT="$dirs" MOLLY_BROWSER_GPU="$gpu" env -u MOLLY_BROWSER_PROFILE "$app/Contents/MacOS/molly" --verify-bundled-browser "$port" >"$log" 2>&1 &
  pid=$!
  launched="$pid"
  wait "$pid" || code=$?
  launched=""
  if [[ "$code" == 0 ]] && grep -q '^bundled browser loaded the offline smoke page$' "$log"; then
    pass "$label: bundled browser loaded the offline smoke page"
  else
    fail "$label: bundled browser smoke (exit $code): $(tail -n 12 "$log" | tr '\n' ' ')"
  fi

  # The next browser on this folder would get an empty one while this still closes.
  local left i
  for ((i = 0; i < 40; i++)); do
    left="$(pgrep -f -- "$app/Contents/Frameworks/Molly Browser Engine.app" 2>/dev/null || true)"
    [[ -n "$left" ]] || break
    sleep 0.25
  done
  if [[ -z "$left" ]]; then
    pass "$label: no bundled browser or helper processes left"
  else
    fail "$label: bundled browser processes left after quit: $left"
    for pid in $left; do kill -9 "$pid" 2>/dev/null || true; done
  fi
}

smoke_browser() {
  local label="$1" app="$2" dirs="$work/browser-$RANDOM" port=""
  mkdir -p "$dirs"
  if ! serve_page; then
    fail "$label: loopback smoke server failed: $(tail -n 5 "$work/browser-server.log")"
    return
  fi
  load_page "$label" "$app" "$dirs"
  stop_serving
}

# launch_app <label> <Molly.app>: window up, Apple Event quit, exit 0, no survivors.
launch_app() {
  local label="$1" app="$2"
  local dirs="$work/dirs-$RANDOM" log="$work/launch-$RANDOM.log"
  mkdir -p "$dirs"
  echo "==> Launching $label with RUNE_DIRS_ROOT=$dirs"
  RUNE_DIRS_ROOT="$dirs" env -u MOLLY_BROWSER_PROFILE "$app/Contents/MacOS/molly" </dev/null >"$log" 2>&1 &
  local pid=$!
  launched="$pid"
  local seen="" windows=0 i
  for ((i = 0; i < 120; i++)); do
    kill -0 "$pid" 2>/dev/null || break
    seen+=" $(descendants "$pid")"
    windows="$(window_count "$pid")"
    [[ "$windows" -gt 0 ]] && break
    sleep 0.25
  done
  if ! kill -0 "$pid" 2>/dev/null; then
    local code=0
    wait "$pid" || code=$?
    launched=""
    fail "$label: exited ($code) before its window opened: $(tail -n 5 "$log" | tr '\n' ' ')"
    return
  fi
  if [[ "$windows" -gt 0 ]]; then pass "$label: window opened"; else fail "$label: no window within 30 s"; fi
  # Let it settle (agent detection, the update check), still noting what it starts.
  for ((i = 0; i < 12; i++)); do
    seen+=" $(descendants "$pid")"
    sleep 0.25
  done

  quit_pid "$pid" || fail "$label: the quit Apple Event wasn't delivered"
  local code=""
  for ((i = 0; i < 80; i++)); do
    if ! kill -0 "$pid" 2>/dev/null; then
      code=0
      wait "$pid" || code=$?
      break
    fi
    seen+=" $(descendants "$pid")"
    sleep 0.25
  done
  if [[ -z "$code" ]]; then
    kill -9 "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    fail "$label: still running 20 s after quit"
  elif [[ "$code" == 0 ]]; then
    pass "$label: quit cleanly"
  else
    fail "$label: exited $code on quit: $(tail -n 5 "$log" | tr '\n' ' ')"
  fi
  launched=""

  # Nothing it started (agents, terminals, the browser engine) may outlive it.
  sleep 1
  local left=() p
  for p in $(echo "$seen" | tr ' ' '\n' | sort -un); do
    kill -0 "$p" 2>/dev/null && left+=("$p: $(ps -o command= -p "$p" 2>/dev/null | cut -c1-120)")
  done
  while read -r p; do
    [[ -n "$p" ]] && left+=("$p: $(ps -o command= -p "$p" 2>/dev/null | cut -c1-120)")
  done < <(pgrep -f -- "$dirs" 2>/dev/null || true; pgrep -f -- "$app/Contents" 2>/dev/null || true)
  if [[ ${#left[@]} -eq 0 ]]; then
    pass "$label: no molly, agent or engine processes left"
  else
    fail "$label: processes left after quit: ${left[*]}"
    for p in "${left[@]}"; do kill -9 "${p%%:*}" 2>/dev/null || true; done
  fi
}

mollys() { pgrep -f 'Molly\.app/Contents/MacOS/molly' 2>/dev/null || true; }

# open_app <Molly.app> <data folder> [<pid it takes over from>]: through Launch Services, as the Finder
# and Molly's own restart do. Its pid goes in $launched once its window is up.
open_app() {
  local app="$1" dirs="$2" after="${3:-}" before pid i
  before=" $(mollys | tr '\n' ' ')"
  open -n "$app" --env "RUNE_DIRS_ROOT=$dirs" ${after:+--env "RUNE_RELAUNCH_AFTER=$after"} || return 1
  for ((i = 0; i < 120; i++)); do
    for pid in $(mollys); do
      [[ "$before" == *" $pid "* ]] && continue
      launched="$pid"
      [[ "$(window_count "$pid")" -gt 0 ]] && return 0
    done
    sleep 0.25
  done
  return 1
}

gone() {
  local i
  for ((i = 0; i < 80; i++)); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.25; done
  return 1
}

# take_from <dmg> <Molly.app>: copies the app out of a disk image.
take_from() {
  local mnt="$work/take"
  mkdir -p "$mnt"
  hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$mnt" "$1" || return 1
  mounts+=("$mnt")
  local code=0
  ditto "$mnt/Molly.app" "$2" || code=1
  hdiutil detach -quiet "$mnt" 2>/dev/null || hdiutil detach -quiet -force "$mnt" 2>/dev/null || true
  return "$code"
}

# update_published <Molly-<ver>-<cpu>.dmg>: puts this build in the published Molly's place while that
# one is open, with the steps of `install` in src/update_install.rs. The published app can't be made to
# take this file itself, since it only takes one from the release page.
update_published() {
  local dmg="$1" cpu name label
  cpu="$(basename "$dmg" .dmg)"; cpu="${cpu#Molly-"$version"-}"
  name="Molly-$published-$cpu.dmg"
  label="$published to this build"
  echo "==> Updating the published Molly $published ($cpu)"
  if ! curl -fsSL --retry 3 --connect-timeout 20 --max-time 400 -o "$work/$name" \
    "https://github.com/trymolly-ai/molly/releases/download/v$published/$name"; then
    fail "$label: couldn't download $name"
    return
  fi
  if ! echo "$(published_sha "$cpu")  $work/$name" | shasum -a 256 -c --quiet >/dev/null 2>&1; then
    fail "$label: $name isn't the published file"
    return
  fi

  local folder="$work/Applications" dirs="$work/up" port=""
  local app="$folder/Molly.app" data="$dirs/data/com.chloevpin.molly"
  mkdir -p "$folder" "$data/threads"
  take_from "$work/$name" "$app" || { fail "$label: $name doesn't open"; return; }
  echo '[{"kind":"user","text":"Rename the helper that heats the kiln."},{"kind":"assistant","text":"It is called warm_kiln now."}]' >"$data/threads/1.json"
  echo '{"settings":{"download_updates":false},"threads":[{"id":1,"title":"Rename the kiln helper","project":null,"provider":"claude","created_at":1766700000,"updated_at":1766700000}],"next_thread_id":2,"active_thread":1}' >"$data/workspace.json"
  cp "$data/threads/1.json" "$work/chat.json"

  rm -f "$work/asked"
  serve_page || { fail "$label: loopback smoke server failed"; return; }
  load_page "$published" "$app" "$dirs"
  load_page "$published again" "$app" "$dirs"
  if [[ "$(tail -n 1 "$work/asked")" == *kiln=warm* ]]; then pass "$published saves a cookie"; else fail "$published saved no cookie to keep"; fi
  touch -t 200001010000 "$data/workspace.json"
  touch -t 200101010000 "$work/before"
  if open_app "$app" "$dirs"; then pass "$published opened"; else fail "$published didn't open"; stop_serving; return; fi
  local old="$launched"

  # Molly marks what it downloads, so macOS checks it as it would a download.
  local staged="$folder/.Molly.update-$old.app" aside="$folder/.Molly.app.old-$old"
  cp "$dmg" "$work/update.dmg"
  xattr -w com.apple.quarantine "0083;$(printf %x "$(date +%s)");Molly;$(uuidgen)" "$work/update.dmg"
  take_from "$work/update.dmg" "$staged" || { fail "$label: the new app couldn't be copied"; stop_serving; return; }
  mv "$app" "$aside"
  mv "$staged" "$app"
  rm -rf "$aside"
  sleep 1
  if kill -0 "$old" 2>/dev/null; then pass "$label: the open one carries on until it quits"; else fail "$label: the open one ended"; fi

  # Molly saves its list of chats whenever it opens, so an old date means that it used another folder.
  # The new one waits for the old one to end, and the date goes back in between.
  [[ "$data/workspace.json" -nt "$work/before" ]] || fail "$published never opened the chat"
  { while kill -0 "$old" 2>/dev/null; do sleep 0.01; done; touch -t 200001010000 "$data/workspace.json"; } &
  quit_pid "$old" || fail "$label: the quit Apple Event wasn't delivered"
  launched=""
  # Only when nothing started at all: a new Molly that starts and then hangs has to fail.
  if ! open_app "$app" "$dirs" "$old" && [[ -z "$launched" ]] && xattr -p com.apple.quarantine "$app" >/dev/null 2>&1; then
    echo "  note: macOS held the new app back, as for any download without a Developer ID; opening it as Open Anyway would"
    xattr -dr com.apple.quarantine "$app"
    open_app "$app" "$dirs" "$old" || true
  fi
  local new="$launched" at=""
  if gone "$old"; then pass "$label: the old one quit"; else fail "$label: the old one still runs"; kill -9 "$old" 2>/dev/null || true; fi
  if [[ -n "$new" && "$(window_count "$new")" -gt 0 ]]; then
    pass "$label: the new one opened"
    # From anywhere else, as macOS may run a download, its browser wouldn't find its cookies.
    at="$(ps -o comm= -p "$new" || true)"
    if [[ "$at" == "$app/Contents/MacOS/molly" ]]; then pass "$label: it runs where it's installed"; else fail "$label: it runs from $at"; fi
    sleep 3
    quit_pid "$new" || fail "$label: the quit Apple Event wasn't delivered to the new one"
    if gone "$new"; then pass "$label: the new one quit"; else fail "$label: the new one still runs 20 s after quit"; kill -9 "$new" 2>/dev/null || true; fi
  else
    fail "$label: the new one didn't open"
    [[ -z "$new" ]] || kill -9 "$new" 2>/dev/null || true
  fi
  launched=""

  load_page "$label" "$app" "$dirs"
  stop_serving
  if [[ "$(tail -n 1 "$work/asked")" == *kiln=warm* ]]; then pass "$label: the cookie is kept"; else fail "$label: the cookie is gone"; fi
  if [[ ! "$data/workspace.json" -nt "$work/before" ]]; then
    fail "$label: the new one never opened the chat"
  elif cmp -s "$work/chat.json" "$data/threads/1.json" && grep -q '"Rename the kiln helper"' "$data/workspace.json"; then
    pass "$label: the chat is kept"
  else
    fail "$label: the chat is gone or changed"
  fi
}

echo "==> Verifying $out (Molly $version)"
if [[ -f "$out/SHA256SUMS.txt" ]]; then
  if (cd "$out" && shasum -a 256 -c --quiet SHA256SUMS.txt >/dev/null 2>"$work/sums.err"); then
    pass "SHA256SUMS.txt"
  else
    fail "SHA256SUMS.txt doesn't match: $(tr '\n' ' ' <"$work/sums.err")"
  fi
else
  fail "no SHA256SUMS.txt"
fi
[[ -f "$out/molly-manual-mac.yml" ]] && grep -q "^version: $version\$" "$out/molly-manual-mac.yml" \
  && pass "molly-manual-mac.yml is $version" || fail "molly-manual-mac.yml is missing or not $version"

host_arch="$(uname -m)"
zips=()
for zip in "$out"/Molly-"$version"-*.zip; do [[ -f "$zip" ]] && zips+=("$zip"); done
[[ ${#zips[@]} -gt 0 ]] || fail "no Molly-$version-*.zip in $out"
for zip in "${zips[@]+"${zips[@]}"}"; do
  name="$(basename "$zip")"
  case "$name" in
    *-arm64.zip) arch=arm64 ;;
    *-x64.zip) arch=x86_64 ;;
    *) fail "$name: no arch in its name"; continue ;;
  esac
  echo "==> $name"
  dir="$work/${name%.zip}"
  mkdir -p "$dir"
  if ! ditto -x -k "$zip" "$dir"; then fail "$name: doesn't unzip"; continue; fi
  if [[ ! -d "$dir/Molly.app" ]]; then fail "$name: no Molly.app at its top"; continue; fi
  check_app "$name" "$dir/Molly.app" "$arch"
  if [[ "$launch" == 1 && "$arch" == "$host_arch" ]]; then
    if [[ -d "$dir/Molly.app/Contents/Frameworks/Molly Browser Engine.app" ]]; then
      smoke_browser "$name" "$dir/Molly.app"
    fi
    launch_app "$name" "$dir/Molly.app"
  fi
done

updated=0
for dmg in "$out"/Molly-"$version"-*.dmg; do
  [[ -f "$dmg" ]] || continue
  name="$(basename "$dmg")"
  echo "==> $name"
  case "$name" in
    *-Apple-Silicon.dmg) arch=arm64 ;;
    *-Intel.dmg) arch=x86_64 ;;
    *) fail "$name: no arch in its name"; continue ;;
  esac
  if ! hdiutil verify -quiet "$dmg" 2>/dev/null; then fail "$name: hdiutil verify failed"; continue; fi
  mnt="$work/mnt-${name%.dmg}"
  mkdir -p "$mnt"
  if ! hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$mnt" "$dmg"; then
    fail "$name: doesn't mount"
    continue
  fi
  mounts+=("$mnt")
  [[ "$(readlink "$mnt/Applications")" == /Applications ]] && pass "$name: Applications link" || fail "$name: invalid Applications link"
  if [[ -s "$mnt/.DS_Store" ]] && cmp -s "$root/packaging/Installer.tiff" "$mnt/.background.tiff"; then
    pass "$name: Finder layout and installer background"
  else
    fail "$name: missing Finder layout or incorrect installer background"
  fi
  if iconutil -c iconset "$mnt/.VolumeIcon.icns" -o "$work/$arch.iconset" &&
    [[ -s "$work/$arch.iconset/icon_32x32@2x.png" && -s "$work/$arch.iconset/icon_512x512@2x.png" ]] &&
    ! cmp -s "$mnt/.VolumeIcon.icns" "$mnt/Molly.app/Contents/Resources/Molly.icns"; then
    pass "$name: dedicated mounted disk icon"
  else
    fail "$name: missing or invalid mounted disk icon"
  fi
  check_app "$name" "$mnt/Molly.app" "$arch"
  has_browser=0
  [[ ! -d "$mnt/Molly.app/Contents/Frameworks/Molly Browser Engine.app" ]] || has_browser=1
  hdiutil detach -quiet "$mnt" 2>/dev/null || true
  if [[ "$launch" == 1 && "$arch" == "$host_arch" ]]; then
    updated=1
    if [[ "$has_browser" == 1 ]]; then update_published "$dmg"; else echo "  not tried: updating the published Molly, since this build has no browser"; fi
  fi
done
[[ "$launch" == 0 || "$updated" == 1 ]] || fail "no DMG for this Mac, so updating the published Molly wasn't tried"

echo
if [[ ${#failures[@]} -eq 0 ]]; then
  echo "verify-app: $out passed"
else
  echo "verify-app: ${#failures[@]} check(s) failed:" >&2
  printf '  - %s\n' "${failures[@]}" >&2
  exit 1
fi
