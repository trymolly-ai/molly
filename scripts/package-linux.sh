#!/usr/bin/env bash
# Builds Molly for Linux on this Linux machine (x86_64 or aarch64) and packs
# Molly-<ver>-linux-<arch>.tar.gz: the program, its icon, an app menu entry, its third-party
# notices and install.sh, which installs it for this user under ~/.local (no root needed).
# Molly links against the system's own graphics, input and font libraries, so it's built on
# Linux, not cross-built from a Mac. Includes the browser engine for the same architecture.
# A program runs only where glibc is at least as new as the one it was built for, so Molly is built
# for glibc 2.35 (Ubuntu 22.04, Debian 12, Fedora 36 and later) with cargo-zigbuild, whatever this
# machine has: pip install cargo-zigbuild ziglang
#
# usage: scripts/package-linux.sh [--check] [--skip-tests] [out-dir]
#   --check   tests and a release build only, then stop
#   --skip-tests   for GitHub's Release workflow, which runs the tests beside this
#   out-dir   where the archive is written (required to pack)
set -euo pipefail

die() { echo "package-linux: $*" >&2; exit 1; }

[[ "$(uname -s)" == Linux ]] || die "run this on Linux (Molly links against the system's own libraries)"
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(awk -F'"' '/^version = /{print $2; exit}' "$root/Cargo.toml")"
[[ -n "$version" ]] || die "no version in Cargo.toml"
target="$(rustc -vV | sed -n 's/^host: //p')"
case "$target" in
  x86_64-*-linux-gnu) arch=x64 ;;
  aarch64-*-linux-gnu) arch=arm64 ;;
  *) die "unsupported host $target (x86_64 or aarch64 Linux with glibc)" ;;
esac

glibc=2.35
cargo zigbuild --help >/dev/null 2>&1 || die "cargo-zigbuild isn't installed (pip install cargo-zigbuild ziglang)"

# The newest glibc a program asks for.
glibc_of() { LC_ALL=C objdump -T "$1" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -1; }
runs_on_glibc() {
  local needs
  needs="$(glibc_of "$1")"
  [[ "$(printf '%s\n' "$needs" "$glibc" | sort -V | tail -1)" == "$glibc" ]] || die "$1 needs glibc $needs, newer than $glibc"
}

check=0
skip_tests=0
out=""
for arg in "$@"; do
  case "$arg" in
    --check) check=1 ;;
    --skip-tests) skip_tests=1 ;;
    -*) die "unknown option $arg" ;;
    *) [[ -z "$out" ]] || die "give one output folder"; out="$arg" ;;
  esac
done

if [[ $skip_tests -eq 0 ]]; then
  echo "==> Preflight: cargo test"
  (cd "$root" && cargo test --locked --quiet && cargo test --locked --quiet -p third-party-notices) \
    || die "cargo test failed: fix the tests before packaging"
fi

echo "==> Building Molly $version for $target (release, warnings are errors)"
(cd "$root" && RUSTFLAGS="${RUSTFLAGS:-} -Dwarnings" cargo zigbuild --release --locked --target "$target.$glibc") \
  || die "the release build failed or warned"
exe="${CARGO_TARGET_DIR:-$root/target}/$target/release/molly"
[[ -x "$exe" ]] || die "no molly at $exe"
runs_on_glibc "$exe"
[[ $check -eq 1 ]] && { echo "==> The Linux build checks clean"; exit 0; }
[[ -n "$out" ]] || die "give an output folder to pack into"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
name="Molly-$version-linux-$arch"
stage="$work/$name"
mkdir -p "$stage"
cp "$exe" "$stage/molly"
strip "$stage/molly" 2>/dev/null || true
cp "$root/packaging/Molly-256.png" "$stage/molly.png"

echo "==> Bundling the pinned browser engine for $arch"
engine_out="$work/engine"
"$root/crates/browser-engine/scripts/package-linux.sh" --arch "$arch" "$engine_out"
engine_archive="$(jq -er --arg target "linux-$arch" '.release.targets[$target].url' "$engine_out/index.json")"
tar --zstd -xf "$engine_out/$engine_archive" -C "$stage"
for f in molly-browser-engine molly-browser-engine-helper libcef.so; do runs_on_glibc "$stage/Molly Browser Engine/$f"; done

echo "==> Writing third-party notices for $target"
(cd "$root" && cargo run --quiet --locked -p third-party-notices -- --target "$target" --product Molly \
  --notice "$root/LICENSE" --notice "$root/crates/LICENSE-opencode-rune" --notice "$root/crates/LICENSE-rune-kit" --notice "$root/crates/LICENSE-rune-taffy" --notice "$root/crates/LICENSE-rune-notify" --notice "$root/packaging/fonts/GeistMono-LICENSE.txt" \
  --out "$stage/THIRD-PARTY-NOTICES.txt") || die "third-party notices failed"

# The app menu entry. Its name matches the id Molly's windows report, so the desktop shows
# them under this entry's icon. install.sh fills in where Molly was installed.
cat >"$stage/com.chloevpin.molly.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Molly
GenericName=Coding agent workspace
Comment=Work with coding agents on your projects
Exec=@EXEC@
Icon=com.chloevpin.molly
Terminal=false
Categories=Development;IDE;
StartupWMClass=com.chloevpin.molly
StartupNotify=true
DESKTOP

cat >"$stage/install.sh" <<'INSTALL'
#!/usr/bin/env bash
# Installs Molly for this user: the program in ~/.local/share/molly, a `molly` command in
# ~/.local/bin, and an app menu entry with its icon. `./install.sh --uninstall` removes them;
# Molly's chats and settings stay.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
app="$data/molly"
bin="$HOME/.local/bin"
entry="$data/applications/com.chloevpin.molly.desktop"
icon="$data/icons/hicolor/256x256/apps/com.chloevpin.molly.png"

refresh() {
  command -v update-desktop-database >/dev/null && update-desktop-database -q "$data/applications" || true
  command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
}

if [[ "${1:-}" == "--uninstall" ]]; then
  rm -rf "$app"
  rm -f "$bin/molly" "$entry" "$icon"
  refresh
  echo "Molly is uninstalled. Its chats and settings are still in ~/.local/share/com.chloevpin.molly."
  exit 0
fi

mkdir -p "$app" "$bin" "$(dirname "$entry")" "$(dirname "$icon")"
install -m 755 "$here/molly" "$app/molly"
install -m 644 "$here/THIRD-PARTY-NOTICES.txt" "$app/THIRD-PARTY-NOTICES.txt"
cp -a "$here/Molly Browser Engine" "$app/"
install -m 644 "$here/molly.png" "$icon"
ln -sf "$app/molly" "$bin/molly"
sed "s|@EXEC@|\"$app/molly\"|" "$here/com.chloevpin.molly.desktop" >"$entry"
chmod 644 "$entry"
refresh
echo "Molly is installed. Open it from your app menu, or run: molly"
case ":$PATH:" in
  *":$bin:"*) ;;
  *) echo "Add $bin to your PATH to run \`molly\` from a terminal." ;;
esac
INSTALL
chmod 755 "$stage/install.sh"

cat >"$stage/README.txt" <<README
Molly $version for Linux ($arch)

Install for this user (no root needed):   ./install.sh
Uninstall:                                ./install.sh --uninstall

Molly needs a desktop session (X11 or Wayland) and these system libraries, which desktop
distributions already have: libxkbcommon (and libxkbcommon-x11 on X11), fontconfig, D-Bus and
Vulkan or OpenGL (Mesa). The built-in browser also uses NSS (libnss3), ALSA, CUPS and GTK's
accessibility libraries. It runs on Ubuntu 22.04, Debian 12, Fedora 36 and later. The folder picker uses the desktop's XDG portal, or zenity or kdialog.

Coding agents (Claude Code, Codex, OpenCode and others) are installed separately; Molly finds
them on your PATH. The built-in browser is included.
README

mkdir -p "$out"
archive="$(cd "$out" && pwd)/$name.tar.gz"
rm -f "$archive"
tar -C "$work" -czf "$archive" "$name"
echo "==> $archive"
tar -tzf "$archive"
if command -v sha256sum >/dev/null; then sha256sum "$archive"; else shasum -a 256 "$archive"; fi
