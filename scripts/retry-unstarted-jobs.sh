#!/usr/bin/env bash
# Runs the jobs of workflow run <run id> again that GitHub never found a machine for, which happens to
# Macs: it gives up after about 15 minutes, and the run fails with nothing having been tested.
# A run where anything really failed stays as it is, so a failing test is never tried again until it
# passes. So does a run whose branch has moved on, and one tried 8 times.
# The Retry workflow runs it. Needs gh with GH_TOKEN and GH_REPO.
#
#   scripts/retry-unstarted-jobs.sh <run id> [--dry-run]
set -euo pipefail
if [ $# -lt 1 ] || [ $# -gt 2 ] || [ "${2:---dry-run}" != --dry-run ]; then
  sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2
  exit 64
fi
runs="repos/$GH_REPO/actions/runs/$1"
leave() { echo "left alone: $1"; exit 0; }

{ read -r attempt; read -r sha; read -r branch; } < <(gh api "$runs" --jq '.run_attempt, .head_sha, .head_branch')
[ "$attempt" -lt 8 ] || leave "it was tried $attempt times"
now=$(gh api "repos/$GH_REPO/branches/$(jq -rn --arg b "$branch" '$b|@uri')" --jq .commit.sha 2>/dev/null) || now=""
[ "$now" = "$sha" ] || leave "$branch has moved on"

jobs=$(gh api "$runs/jobs?per_page=100" --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped") | [.id, .runner_id // 0, .name] | @tsv')
waiting=0
while IFS=$'\t' read -r id machine name; do
  case $name in '' | 'All systems') continue ;; esac # The second only repeats what the others said.
  # A newer push also cancels jobs before they start: GitHub's note on the job tells the two apart.
  if [ "$machine" != 0 ] || ! gh api "repos/$GH_REPO/check-runs/$id/annotations" --jq '.[].message' | grep -q 'not acquired by Runner'; then
    leave "$name didn't pass"
  fi
  echo "never got a machine: $name"
  waiting=1
done <<<"$jobs"
[ $waiting = 1 ] || leave "every job had a machine"
[ $# = 1 ] || exit 0
gh api -X POST "$runs/rerun-failed-jobs" --silent
echo "started again, attempt $((attempt + 1))"
