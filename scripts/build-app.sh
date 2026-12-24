#!/usr/bin/env bash
# Builds Molly's release program for one kind of Mac, with warnings as errors, for macOS 13 and later:
# target/<rust-target>/release/molly. scripts/package-app.sh runs it and packs what it makes.
#
#   scripts/build-app.sh aarch64-apple-darwin|x86_64-apple-darwin
set -euo pipefail
[ $# -eq 1 ] || { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 64; }
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=13.0
echo "==> Building Molly for $1 (warnings are errors)"
RUSTFLAGS="${RUSTFLAGS:-} -Dwarnings" cargo build --release --locked --target "$1"
