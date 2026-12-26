#!/usr/bin/env bash
# Puts sccache, which keeps what the compiler made, at <folder> for a GitHub run. It takes a kept result
# only when every source file, setting and crate that went into it is the same, by content, so nothing
# old can be tested. A download that isn't exactly the one written down here is refused.
#
#   scripts/install-sccache.sh <folder>
set -euo pipefail
[ $# -eq 1 ] || { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 64; }

version=v0.23.0
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) for=x86_64-unknown-linux-musl sum=14a7dbbc66390341a5107c442d01e2c79b384d9730eaa5e480c7fbb75133fecb ;;
  Linux-aarch64) for=aarch64-unknown-linux-musl sum=1fbb6f1e11cd2ffff123b448c45d4b436f79f308a7134a9f1bfb3f1138109007 ;;
  Darwin-arm64) for=aarch64-apple-darwin sum=7fb58b9f629842d2922912ba81ef27b06c41f32e2b5b44db389b4a98da55753b ;;
  Darwin-x86_64) for=x86_64-apple-darwin sum=39bb185430daf7bb3fce6e1ddc5be4d97a1cb6824031818d29a1e10ebd1ebf37 ;;
  MINGW*-x86_64 | MSYS*-x86_64) for=x86_64-pc-windows-msvc sum=46af930d69ee37e5a2153813d726b77597517c77a01d0744c56e2d19a4e7bc9d ;;
  *) echo "No sccache for $(uname -sm) here." >&2; exit 1 ;;
esac
name=sccache-$version-$for
mkdir -p "$1"
cd "$1"
curl -fsSL --retry 5 --retry-all-errors -o sccache.tar.gz \
  "https://github.com/mozilla/sccache/releases/download/$version/$name.tar.gz"
if command -v sha256sum >/dev/null; then got=$(sha256sum <sccache.tar.gz); else got=$(shasum -a 256 <sccache.tar.gz); fi
[ "${got%% *}" = "$sum" ] || { echo "This isn't the sccache $version written down here: ${got%% *}" >&2; exit 1; }
tar -xzf sccache.tar.gz --strip-components=1
rm sccache.tar.gz
./sccache --version
