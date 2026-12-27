#!/usr/bin/env bash
# Takes the first Apple Silicon archive that release-macos-build.yml finishes
# for this commit, and cancels the rest of that run.
#
# usage: take-macos-build.sh <tag> <output directory>
#
# A run already on this very commit is used if it holds an archive or is still
# going (the one started before the tag, or an earlier attempt's); otherwise
# one is dispatched on REF_NAME. An archive counts as soon as it is uploaded,
# which is the last step of a build that passed its checks. With two of them
# the older one counts, so that a rerun takes the same one.
#
# The run must be that workflow, in this repository, on GITHUB_SHA: the build
# then ran from the files of the tagged commit. release-macos checks where
# that commit comes from before it signs anything.
#
# Exit 0 with exactly one archive in <output directory>. Exit 1 when no runner
# produced one. The id of a dispatched run is written to DISPATCHED_FILE, for
# the step that cancels it when this job ends early. POLL_SECONDS (default 15)
# spaces the reads; MAX_ERRORS (default 20) bounds failed reads in a row.
# Needs GH_TOKEN with `actions: write`, GITHUB_REPOSITORY, GITHUB_SHA, REF_NAME.
set -euo pipefail
tag="${1:?tag}"; out="${2:?output directory}"
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}" "${REF_NAME:?}" "${DISPATCHED_FILE:?}"
workflow=release-macos-build.yml
api="repos/$GITHUB_REPOSITORY/actions"
poll="${POLL_SECONDS:-15}"

# "<id> <status>" of this workflow's runs on this commit, newest first.
runs() {
  gh api "$api/workflows/$workflow/runs?head_sha=$GITHUB_SHA&per_page=50" --jq "
    [.workflow_runs[] | select(.head_sha == \"$GITHUB_SHA\"
      and .path == \".github/workflows/$workflow\"
      and .head_repository.full_name == \"$GITHUB_REPOSITORY\")]
    | sort_by(-.id)[] | \"\(.id) \(.status)\""
}

# The name of the oldest archive of run $1; nothing without one.
archive_of() {
  gh api "$api/runs/$1/artifacts?per_page=100" --jq '
    [.artifacts[] | select((.name | startswith("macos-archive-")) and (.expired | not))]
    | sort_by(.created_at, .id)[0].name // empty'
}

run="" active=""
listing="$(runs)"
while read -r id status; do
  [ -n "$id" ] || continue
  if [ -n "$(archive_of "$id")" ]; then run="$id"; break; fi
  if [ -z "$active" ] && [ "$status" != completed ]; then active="$id"; fi
done <<<"$listing"
run="${run:-$active}"

if [ -n "$run" ]; then
  echo "Using run $run, already on $GITHUB_SHA."
else
  gh workflow run "$workflow" --repo "$GITHUB_REPOSITORY" --ref "$REF_NAME" -f version="${tag#v}"
  known="$(cut -d' ' -f1 <<<"$listing")"
  for _ in $(seq 1 60); do
    sleep "$poll"
    run="$(runs | cut -d' ' -f1 | grep -vxF -- "${known:-none}" | head -n 1 || true)"
    [ -z "$run" ] || break
  done
  [ -n "$run" ] || { echo "::error::the dispatched macOS build did not appear"; exit 1; }
  echo "$run" > "$DISPATCHED_FILE"
fi
echo "macOS build: https://github.com/$GITHUB_REPOSITORY/actions/runs/$run" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"

SECONDS=0
errors=0
while :; do
  # The status is read first: an archive uploaded between the two reads is
  # then found, and a finished run without one really has none.
  if status="$(gh api "$api/runs/$run" --jq .status)" && name="$(archive_of "$run")"; then
    errors=0
    [ -z "$name" ] || break
    [ "$status" != completed ] || { echo "::error::run $run ended without an archive from any runner"; exit 1; }
  else
    errors=$((errors + 1))
    [ "$errors" -lt "${MAX_ERRORS:-20}" ] || { echo "::error::could not read run $run"; exit 1; }
  fi
  sleep "$poll"
done

mkdir -p "$out"
gh run download "$run" --repo "$GITHUB_REPOSITORY" --name "$name" --dir "$out"
[ "$(ls -A "$out")" = "aethyme-$tag-aarch64-apple-darwin.tar.gz" ] || {
  echo "::error::$name of run $run is not the one archive of $tag: $(ls -A "$out")"
  exit 1
}
echo "Took ${name#macos-archive-}'s archive after waiting ${SECONDS}s." | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
# Free the other runner. A run that has just finished refuses this.
[ "$status" = completed ] || gh run cancel "$run" --repo "$GITHUB_REPOSITORY" || true
