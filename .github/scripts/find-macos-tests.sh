#!/usr/bin/env bash
# Finds a macos-tests.yml run that passed on this very commit, such as the one
# started on the release branch before the tag, so a tag does not repeat it.
#
# usage: find-macos-tests.sh
#
# Prints `run=<id>` when such a run passed, `run=` when the suite must run here.
# The newest run that was not cancelled decides; one still going is waited for.
# Only a run of that workflow, dispatched in this repository on GITHUB_SHA,
# counts: it then ran the commands of the tagged commit on its files.
#
# Always exits 0 with an answer: when the runs cannot be read, the answer is
# to run the suite. POLL_SECONDS (default 30) spaces the reads, MAX_ERRORS
# (default 20) bounds failed reads in a row.
# Needs GH_TOKEN with `actions: read`, GITHUB_REPOSITORY and GITHUB_SHA.
set -euo pipefail
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}"
workflow=macos-tests.yml

# "<id> <status> <conclusion>" of the run that decides; nothing without one.
newest() {
  gh api "repos/$GITHUB_REPOSITORY/actions/workflows/$workflow/runs?head_sha=$GITHUB_SHA&per_page=50" --jq "
    [.workflow_runs[] | select(.head_sha == \"$GITHUB_SHA\"
      and .path == \".github/workflows/$workflow\"
      and .event == \"workflow_dispatch\"
      and .head_repository.full_name == \"$GITHUB_REPOSITORY\"
      and .conclusion != \"cancelled\")]
    | sort_by(-.id)[0] // empty | \"\(.id) \(.status) \(.conclusion)\""
}

errors=0 announced=""
while :; do
  if found="$(newest)"; then
    errors=0
    read -r id status conclusion <<<"$found" || true
    case "$status $conclusion" in
      " ") echo "No earlier run on $GITHUB_SHA; the suite runs here." >&2; echo "run="; exit 0 ;;
      "completed success") echo "Run $id passed on $GITHUB_SHA." >&2; echo "run=$id"; exit 0 ;;
      "completed "*) echo "Run $id ended as $conclusion; the suite runs here." >&2; echo "run="; exit 0 ;;
    esac
    [ "$announced" = "$id" ] || echo "Waiting for run $id, already on $GITHUB_SHA." >&2
    announced="$id"
  else
    errors=$((errors + 1))
    if [ "$errors" -ge "${MAX_ERRORS:-20}" ]; then
      echo "::warning::could not read the macOS test runs; the suite runs here" >&2
      echo "run="; exit 0
    fi
  fi
  sleep "${POLL_SECONDS:-30}"
done
