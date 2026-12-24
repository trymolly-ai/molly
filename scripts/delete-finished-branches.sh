#!/usr/bin/env bash
# Deletes the branches on GitHub whose work is in main, and says why it keeps each other one.
# Work often lands in main as one new commit, so a branch counts as finished when it's part of main, or
# when merging it into some commit of main since they parted would have changed nothing.
# Kept: main, protected branches, a branch with an open pull request, one with anything main hasn't had,
# and one pushed to within the hour, since someone may be about to push again.
# Only branches are ever deleted, never tags, and only if they still hold what was looked at here.
# The Tidy branches workflow runs it. Needs a full clone and gh with GH_TOKEN and GH_REPO.
#
#   scripts/delete-finished-branches.sh [--dry-run]
set -euo pipefail
dry=0
case ${1:-} in
  '') ;;
  --dry-run) dry=1 ;;
  *) sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 64 ;;
esac

git fetch --quiet --prune origin '+refs/heads/*:refs/remotes/origin/*'
main=$(git rev-parse refs/remotes/origin/main)

# Whether all that `$1` holds was in main at some point.
in_main() {
  local base commit merged
  git merge-base --is-ancestor "$1" "$main" && return 0
  base=$(git merge-base "$1" "$main") || return 1
  for commit in $(git rev-list --first-parent "$base..$main"); do
    merged=$(git merge-tree --write-tree "$commit" "$1" 2>/dev/null) || continue
    [ "$merged" != "$(git rev-parse "$commit^{tree}")" ] || return 0
  done
  return 1
}

failed=0
while read -r sha ref; do
  branch=${ref#refs/remotes/origin/}
  case $branch in main | HEAD) continue ;; esac
  if ! in_main "$sha"; then echo "kept     $branch: it has work that isn't in main"; continue; fi
  # Each question to GitHub that gets no answer keeps the branch.
  if ! protected=$(gh api "repos/$GH_REPO/branches/$(jq -rn --arg b "$branch" '$b|@uri')" --jq .protected) ||
    ! pulls=$(gh api --method GET "repos/$GH_REPO/pulls" -f state=open -f head="${GH_REPO%%/*}:$branch" --jq length) ||
    ! pushed=$(gh api --method GET "repos/$GH_REPO/activity" -f ref="refs/heads/$branch" -f per_page=1 --jq '.[0].timestamp | fromdate') ||
    ! [[ $pushed =~ ^[0-9]+$ ]]; then
    echo "kept     $branch: GitHub didn't answer about it"; failed=1; continue
  fi
  if [ "$protected" != false ]; then echo "kept     $branch: it's protected"; continue; fi
  if [ "$pulls" != 0 ]; then echo "kept     $branch: it has an open pull request"; continue; fi
  if [ $(($(date +%s) - pushed)) -lt 3600 ]; then echo "kept     $branch: pushed to within the hour"; continue; fi
  if [ $dry = 1 ]; then echo "finished $branch ($sha)"; continue; fi
  # The commit stays in the log, so a branch can be put back.
  if git push --quiet --force-with-lease="refs/heads/$branch:$sha" origin ":refs/heads/$branch"; then
    echo "deleted  $branch ($sha)"
  else
    echo "kept     $branch: GitHub didn't delete it"; failed=1
  fi
done < <(git for-each-ref --format='%(objectname) %(refname)' refs/remotes/origin)
exit $failed
