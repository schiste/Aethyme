#!/usr/bin/env bash
# Refuses a release while the whole macOS suite is red.
#
# usage: check-macos-suite.sh
#
# A release waits only for the tests of Mac-specific code
# (macos-specific-tests.py). The whole suite runs in the background on main
# (macos-suite.yml), and its newest verdict decides here: a failure blocks
# every release until a later run on main passes. A cancelled run is no verdict,
# and a run still going is not waited for.
#
# Fails closed: without a verdict, or when the runs cannot be read
# (MAX_ERRORS, default 5, reads in a row), the release stops.
# Needs GH_TOKEN with `actions: read` and GITHUB_REPOSITORY.
set -euo pipefail
: "${GITHUB_REPOSITORY:?}"
workflow=macos-suite.yml

for _ in $(seq 1 "${MAX_ERRORS:-5}"); do
  if found="$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/$workflow/runs?branch=main&status=completed&per_page=30" --jq "
      [.workflow_runs[] | select(.head_branch == \"main\"
        and .path == \".github/workflows/$workflow\"
        and .head_repository.full_name == \"$GITHUB_REPOSITORY\"
        and .conclusion != \"cancelled\")]
      | sort_by(-.id)[0] // empty | \"\(.id) \(.conclusion) \(.head_sha)\"")"; then
    read -r id conclusion sha <<<"$found" || true
    case "$conclusion" in
      success) echo "The whole macOS suite passed on main at $sha (run $id)."; exit 0 ;;
      "") echo "::error::the whole macOS suite has no verdict on main; dispatch $workflow on main and release once it passed"; exit 1 ;;
      *) echo "::error::the whole macOS suite failed on main at $sha: https://github.com/$GITHUB_REPOSITORY/actions/runs/$id ($conclusion). Fix it, dispatch $workflow on main, and release once it passed"; exit 1 ;;
    esac
  fi
  sleep "${POLL_SECONDS:-10}"
done
echo "::error::could not read the runs of $workflow; nothing is released on an unknown verdict"
exit 1
