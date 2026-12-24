#!/usr/bin/env bash
# Cross-builds Molly for Windows (x86_64-pc-windows-gnu through mingw-w64) and packs
# Molly-<ver>-windows-x64-setup.exe, the installer people get (packaging/windows/molly.nsi), with
# molly.exe, notices, and its bundled CEF engine.
# A Mac or Linux can compile and inspect it, not run it: Windows testing needs a Windows machine.
# Needs mingw-w64 and NSIS (brew install mingw-w64 makensis; apt-get install g++-mingw-w64-x86-64 nsis).
#
# usage: scripts/package-windows.sh [--check] [--engine-app <dir>] [out-dir]
#        scripts/package-windows.sh --verify-exe <molly.exe>
#   --check   build-check only (fast), then stop
#   --verify-exe   verify a packaged executable has no COFF symbol table
#   --engine-app   "Molly Browser Engine" from package-windows.ps1 -Arch x64 -StageOnly
#   out-dir   where the installer is written (required to pack)
set -euo pipefail

die() { echo "package-windows: $*" >&2; exit 1; }

mingw_tool() {
  command -v x86_64-w64-mingw32-gcc >/dev/null || die "mingw-w64 isn't installed (brew install mingw-w64)"
  x86_64-w64-mingw32-gcc "-print-prog-name=$1"
}

verify_exe() {
  local objdump headers
  objdump="$(mingw_tool objdump)" || exit 1
  headers="$(LC_ALL=C "$objdump" -f "$1")" || die "could not inspect $1"
  [[ "$headers" == *"file format pei-x86-64"* ]] || die "$1 is not an x64 Windows executable"
  [[ "$headers" != *HAS_SYMS* ]] || die "$1 contains a COFF symbol table"
  echo "==> No COFF symbol table: $1"
}

if [[ "${1:-}" == --verify-exe ]]; then
  [[ $# -eq 2 ]] || die "pass one executable to --verify-exe"
  verify_exe "$2"
  exit 0
fi

target=x86_64-pc-windows-gnu
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(awk -F'"' '/^version = /{print $2; exit}' "$root/Cargo.toml")"
[[ -n "$version" ]] || die "no version in Cargo.toml"

check=0
out=""
engine_app=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) check=1 ;;
    --engine-app) [[ $# -ge 2 ]] || die "give the staged engine directory"; engine_app="$2"; shift ;;
    -*) die "unknown option $1" ;;
    *) [[ -z "$out" ]] || die "give one output folder"; out="$1" ;;
  esac
  shift
done

if [[ $check -eq 0 ]]; then
  [[ -n "$out" ]] || die "give an output folder to pack into"
  [[ -d "$engine_app" ]] || die "pass --engine-app from crates/browser-engine/scripts/package-windows.ps1 -Arch x64 -StageOnly"
  for f in molly-browser-engine.exe molly-browser-engine.dll chrome_elf.dll libcef.dll \
      dxcompiler.dll d3dcompiler_47.dll vk_swiftshader.dll vk_swiftshader_icd.json vulkan-1.dll \
      resources.pak chrome_100_percent.pak chrome_200_percent.pak icudtl.dat v8_context_snapshot.bin \
      locales/en-US.pak CREDITS.html LICENSE.txt; do
    [[ -s "$engine_app/$f" ]] || die "staged engine is missing $f"
  done
  for f in molly-browser-engine.exe molly-browser-engine.dll libcef.dll; do
    [[ "$(file -b "$engine_app/$f")" == *PE32+*x86-64* ]] || die "$f is not an x64 Windows binary"
  done
fi

command -v x86_64-w64-mingw32-gcc >/dev/null || die "mingw-w64 isn't installed (brew install mingw-w64)"
echo "==> Checking Molly $version for Windows ($target)"
(cd "$root" && RUSTFLAGS="${RUSTFLAGS:-} -Dwarnings" cargo check --locked --target "$target") \
  || die "the Windows check failed or warned"
[[ $check -eq 1 ]] && { echo "==> The Windows build checks clean"; exit 0; }

command -v makensis >/dev/null || die "NSIS isn't installed (brew install makensis, or apt-get install nsis)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# What Explorer, the taskbar and Task Manager show for molly.exe: its icon, name and version.
numbers="${version//./,},0"
cat >"$work/molly.rc" <<RC
1 ICON "$root/packaging/Molly.ico"
1 VERSIONINFO
FILEVERSION $numbers
PRODUCTVERSION $numbers
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "ProductName", "Molly"
      VALUE "FileDescription", "Molly"
      VALUE "CompanyName", "ChloeVPin"
      VALUE "FileVersion", "$version"
      VALUE "ProductVersion", "$version"
      VALUE "OriginalFilename", "molly.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
RC
x86_64-w64-mingw32-windres "$work/molly.rc" -O coff -o "$work/molly-rc.o" || die "couldn't make molly.exe's icon"

echo "==> Building Molly $version for Windows (release, warnings are errors)"
(cd "$root" && cargo rustc --release --locked --target "$target" --bin molly -- -Dwarnings -C "link-arg=$work/molly-rc.o") \
  || die "the Windows release build failed or warned"
exe="${CARGO_TARGET_DIR:-$root/target}/$target/release/molly.exe"
[[ -f "$exe" ]] || die "no molly.exe at $exe"
file "$exe" | grep -q 'PE32+' || die "molly.exe isn't a 64-bit Windows program"

stage="$work/stage"
mkdir "$stage"
cp "$exe" "$stage/molly.exe"
strip="$(mingw_tool strip)"
"$strip" --strip-all "$stage/molly.exe" || die "could not strip staged molly.exe"
verify_exe "$stage/molly.exe"
cp -R "$engine_app" "$stage/Molly Browser Engine"
# The same notices a Mac build ships; the generator runs on this machine.
(cd "$root" && cargo run --quiet --locked -p third-party-notices -- --target "$target" --product Molly \
  --notice "$root/LICENSE" --notice "$root/crates/LICENSE-opencode-rune" --notice "$root/crates/LICENSE-rune-kit" --notice "$root/crates/LICENSE-rune-taffy" --notice "$root/crates/LICENSE-rune-notify" --notice "$root/packaging/fonts/GeistMono-LICENSE.txt" \
  --out "$stage/THIRD-PARTY-NOTICES.txt") \
  || die "third-party notices failed"

mkdir -p "$out"
setup="$(cd "$out" && pwd)/Molly-$version-windows-x64-setup.exe"
rm -f "$setup"
makensis -V2 -WX "-DVERSION=$version" "-DSTAGE=$stage" "-DICON=$root/packaging/Molly.ico" "-DOUT=$setup" \
  "$root/packaging/windows/molly.nsi" || die "the installer couldn't be made"
echo "==> $setup"
if command -v sha256sum >/dev/null; then sha256sum "$setup"; else shasum -a 256 "$setup"; fi
