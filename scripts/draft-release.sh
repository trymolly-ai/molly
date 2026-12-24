#!/usr/bin/env bash
# Puts a version's files in a draft release on GitHub, with their checksums and a page to finish by
# hand. Nobody else sees a draft, and this never publishes one or touches one that's published.
# Running it again replaces the draft's files and leaves its page as it was edited.
# Publishing the draft makes the vX.Y.Z tag at the commit the files were built from.
# The Release workflow runs it. Needs gh with GH_TOKEN and GH_REPO.
#
#   scripts/draft-release.sh <x.y.z> <folder with the packaged files> <commit>
set -euo pipefail
[ $# -eq 3 ] || { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 64; }
version=$1 tag=v$1 commit=$3
notes=$(cd "$(dirname "$0")/.." && pwd)/docs/release-notes/$version.md
cd "$2"

# Molly looks for exactly these names when it updates.
files=(
  "Molly-$version-Apple-Silicon.dmg" "Molly-$version-Intel.dmg"
  "Molly-$version-windows-x64-setup.exe"
  "Molly-$version-linux-x64.tar.gz" "Molly-$version-linux-arm64.tar.gz"
)
for f in "${files[@]}"; do [ -s "$f" ] || { echo "draft-release: no $f" >&2; exit 1; }; done
sha256sum "${files[@]}" >SHA256SUMS.txt
cat SHA256SUMS.txt

at="https://github.com/$GH_REPO/releases/download/$tag"
{
  echo "**Mac:** [Apple silicon]($at/${files[0]}) · [Intel]($at/${files[1]}) · macOS 13 or later"
  echo
  echo "**Windows:** [Installer]($at/${files[2]}) · Windows 10 or later"
  echo
  echo "**Linux:** [x64]($at/${files[3]}) · [ARM]($at/${files[4]}) · Ubuntu 22.04, Debian 12, Fedora 36 or later"
  echo
  if [ -f "$notes" ]; then cat "$notes"; else echo "What's new in $version goes here."; fi
} >"${TMPDIR:-/tmp}/page.md"

case $(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null || true) in
  true) gh release edit "$tag" --draft --target "$commit" ;;
  false) echo "draft-release: $tag is already published" >&2; exit 1 ;;
  *) gh release create "$tag" --draft --target "$commit" --title "Molly $version" --notes-file "${TMPDIR:-/tmp}/page.md" ;;
esac
gh release upload "$tag" "${files[@]}" SHA256SUMS.txt --clobber
