#!/usr/bin/env bash
# Checks a packed Molly for Linux the way a person gets it: unpacks the archive, runs install.sh in a
# home folder of its own, opens the installed app, loads a page in its browser, quits, then uninstalls.
# Needs a display (or Xvfb), python3 and xdotool, on the archive's own architecture.
#
# usage: scripts/verify-linux.sh <Molly-<ver>-linux-<arch>.tar.gz>
set -uo pipefail

die() { echo "verify-linux: $*" >&2; exit 1; }
[[ $# -eq 1 && -f "$1" ]] || die "give the packed archive"
archive="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
name="$(basename "$archive" .tar.gz)"
for tool in python3 xdotool; do command -v "$tool" >/dev/null || die "$tool isn't installed"; done

failures=0
pass() { echo "  ok    $*"; }
fail() { echo "  FAIL  $*"; failures=$((failures + 1)); }
check() { local what="$1"; shift; if "$@"; then pass "$what"; else fail "$what"; fi; }

work="$(mktemp -d)"
server="" xvfb="" app_pid=""
finish() {
  for pid in "$app_pid" "$server" "$xvfb"; do [[ -z "$pid" ]] || kill "$pid" 2>/dev/null || true; done
  rm -rf "$work"
}
trap finish EXIT

if [[ -z "${DISPLAY:-}" ]]; then
  command -v Xvfb >/dev/null || die "no display, and Xvfb isn't installed"
  Xvfb -displayfd 3 -screen 0 1400x900x24 3>"$work/display" >/dev/null 2>&1 &
  xvfb=$!
  for ((i = 0; i < 50; i++)); do [[ -s "$work/display" ]] && break; sleep 0.1; done
  [[ -s "$work/display" ]] || die "Xvfb didn't start"
  DISPLAY=":$(cat "$work/display")"
  export DISPLAY
fi

# Asks a window to close as its close button does. xdotool's `windowclose` destroys it instead.
ask_to_close() {
  python3 -I - "$1" <<'PY'
import ctypes, sys

class ClientMessage(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
                ("display", ctypes.c_void_p), ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
                ("format", ctypes.c_int), ("data", ctypes.c_long * 5), ("pad", ctypes.c_long * 24)]

x = ctypes.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
x.XInternAtom.restype = ctypes.c_ulong
x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
x.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
x.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
display = x.XOpenDisplay(None)
window = int(sys.argv[1])
message = ClientMessage(type=33, display=display, window=window, format=32,
                        message_type=x.XInternAtom(display, b"WM_PROTOCOLS", 0))
message.data[0] = x.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
x.XSendEvent(display, window, 0, 0, ctypes.byref(message))
x.XSync(display, 0)
PY
}

# A home folder of its own, so this computer's Molly is neither used nor changed.
export HOME="$work/home"
unset XDG_DATA_HOME XDG_CONFIG_HOME XDG_STATE_HOME XDG_CACHE_HOME WAYLAND_DISPLAY MOLLY_BROWSER_PROFILE MOLLY_BROWSER_ENGINE_APP MOLLY_BROWSER_ENGINE_BIN
export XDG_RUNTIME_DIR="$work/run"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$work/unpacked"
chmod 700 "$XDG_RUNTIME_DIR"

echo "==> Installing $name"
tar -xzf "$archive" -C "$work/unpacked" || die "the archive doesn't unpack"
package="$work/unpacked/$name"
(cd / && "$package/install.sh") >"$work/install.log" 2>&1 || fail "install.sh: $(tail -3 "$work/install.log")"
app="$HOME/.local/share/molly"
entry="$HOME/.local/share/applications/com.chloevpin.molly.desktop"
check "the app is installed" test -x "$app/molly"
check "\`molly\` runs from ~/.local/bin" test "$(readlink -f "$HOME/.local/bin/molly")" = "$app/molly"
check "the app menu entry opens it" grep -qxF "Exec=\"$app/molly\"" "$entry"
if command -v desktop-file-validate >/dev/null; then check "the app menu entry is valid" desktop-file-validate "$entry"; fi
for needle in "GNU GENERAL PUBLIC LICENSE" "LICENSE-opencode-rune" "Inter-LICENSE.txt" "GeistMono-LICENSE.txt"; do
  check "the notices have $needle" grep -qF -- "$needle" "$app/THIRD-PARTY-NOTICES.txt"
done
for f in "$app/molly" "$app/Molly Browser Engine/"{molly-browser-engine,molly-browser-engine-helper,libcef.so}; do
  missing="$(ldd "$f" 2>&1 | grep -E 'not found|not a dynamic' || true)"
  check "every library of $(basename "$f") is here${missing:+: $missing}" test -z "$missing"
done

echo "==> Opening it"
"$HOME/.local/bin/molly" </dev/null >"$work/molly.log" 2>&1 &
app_pid=$!
window=""
for ((i = 0; i < 120; i++)); do
  kill -0 "$app_pid" 2>/dev/null || break
  window="$(xdotool search --onlyvisible --class com.chloevpin.molly 2>/dev/null | tail -1)"
  [[ -z "$window" ]] || break
  sleep 0.25
done
if [[ -n "$window" ]]; then
  pass "its window opened"
  sleep 3
  ask_to_close "$window"
  for ((i = 0; i < 80; i++)); do kill -0 "$app_pid" 2>/dev/null || break; sleep 0.25; done
  if kill -0 "$app_pid" 2>/dev/null; then fail "it still runs 20 seconds after its window closed"
  else code=0; wait "$app_pid" || code=$?; app_pid=""; check "it quit cleanly (exit $code)" test "$code" = 0; fi
else
  fail "no window within 30 seconds: $(tail -5 "$work/molly.log")"
fi

echo "==> Loading a page in its browser"
python3 -Iu - >"$work/port" 2>/dev/null <<'PY' &
from http.server import BaseHTTPRequestHandler, HTTPServer

class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"<title>Molly offline browser smoke</title><p>Local page</p>")

with HTTPServer(("127.0.0.1", 0), Page) as server:
    print(server.server_port)
    server.serve_forever()
PY
server=$!
for ((i = 0; i < 50; i++)); do [[ -s "$work/port" ]] && break; sleep 0.1; done
code=0
RUNE_DIRS_ROOT="$work/browser" timeout 90 "$app/molly" --verify-bundled-browser "$(cat "$work/port")" >"$work/browser.log" 2>&1 || code=$?
if [[ $code -eq 0 ]] && grep -qx 'bundled browser loaded the offline smoke page' "$work/browser.log"; then
  pass "the page loaded"
else
  fail "the page didn't load (exit $code): $(tail -12 "$work/browser.log")"
fi
for ((i = 0; i < 40; i++)); do left="$(pgrep -f -- "$app/" || true)"; [[ -n "$left" ]] || break; sleep 0.25; done
check "nothing it started is left running" test -z "$left"

echo "==> Uninstalling"
"$package/install.sh" --uninstall >/dev/null 2>&1 || fail "install.sh --uninstall"
check "the app, command and menu entry are gone" test ! -e "$app" -a ! -L "$HOME/.local/bin/molly" -a ! -e "$entry"
check "chats and settings stay" test -d "$HOME/.local/share/com.chloevpin.molly"

[[ $failures -eq 0 ]] || { echo "==> $failures checks failed"; exit 1; }
echo "==> Every check passed"
