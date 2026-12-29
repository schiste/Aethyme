#!/usr/bin/env bash
# Takes the Linux or Windows archive that a build before the tag finished for
# this very commit, so that a release does not wait for it to be built again.
#
# usage: take-early-archive.sh <tag> <target> <output directory> [other artifact...]
#
# The build is release.yml dispatched on the release branch with
# `builds_only=true` (releasing.md, step 5). v0.8.297 was public for macOS six
# minutes after its tag, then waited seven more for one Linux build.
#
# Writes `taken=true` or `taken=false` to GITHUB_OUTPUT and always exits 0:
# without an archive the job builds it. A run still going is waited for. Only a
# run of release.yml, dispatched in this repository on GITHUB_SHA, counts: it
# built the files of the tagged commit, and an artifact is uploaded only after
# the checks of its build passed. release-macos and release verify where that
# commit comes from before they sign anything.
#
# POLL_SECONDS (default 15) spaces the reads, MAX_ERRORS (default 20) bounds
# failed reads in a row. Needs GH_TOKEN with `actions: read`,
# GITHUB_REPOSITORY, GITHUB_SHA and GITHUB_OUTPUT.
set -euo pipefail
tag="${1:?tag}"; target="${2:?target}"; out="${3:?output directory}"; shift 3
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}" "${GITHUB_OUTPUT:?}"
api="repos/$GITHUB_REPOSITORY/actions"
wanted="$(printf '%s\n' "aethyme-$target" "$@")"

answer() { echo "$2"; echo "taken=$1" >> "$GITHUB_OUTPUT"; exit 0; }

# "<id> <status>" of the dispatched runs on this commit, newest first.
runs() {
  gh api "$api/workflows/release.yml/runs?head_sha=$GITHUB_SHA&event=workflow_dispatch&per_page=50" --jq "
    [.workflow_runs[] | select(.head_sha == \"$GITHUB_SHA\"
      and .path == \".github/workflows/release.yml\"
      and .event == \"workflow_dispatch\"
      and .head_repository.full_name == \"$GITHUB_REPOSITORY\")]
    | sort_by(-.id)[] | \"\(.id) \(.status)\""
}

# Succeeds when run $1 still holds every wanted artifact.
holds_all() {
  local names
  names="$(gh api "$api/runs/$1/artifacts?per_page=100" --jq '.artifacts[] | select(.expired | not) | .name')" || return 1
  [ -z "$(comm -23 <(sort <<<"$wanted") <(sort <<<"$names"))" ]
}

errors=0
while :; do
  going=""
  if listing="$(runs)"; then
    errors=0
    while read -r id status; do
      [ -n "$id" ] || continue
      if holds_all "$id"; then
        rm -rf "$out.tmp"; mkdir -p "$out.tmp"
        while read -r name; do
          gh run download "$id" --repo "$GITHUB_REPOSITORY" --name "$name" --dir "$out.tmp" \
            || answer false "::warning::$name of run $id could not be downloaded; building it here"
        done <<<"$wanted"
        case "$target" in *-windows-*) file="aethyme-$tag-$target.zip" ;; *) file="aethyme-$tag-$target.tar.gz" ;; esac
        [ -s "$out.tmp/$file" ] || answer false "::warning::run $id has no $file; building it here"
        mv "$out.tmp" "$out"
        answer true "Took $file from run $id, built on $GITHUB_SHA before the tag."
      fi
      [ "$status" = completed ] || going="$id"
    done <<<"$listing"
    [ -n "$going" ] || answer false "No earlier build of $target on $GITHUB_SHA; building it here."
  else
    errors=$((errors + 1))
    [ "$errors" -lt "${MAX_ERRORS:-20}" ] || answer false "::warning::could not read the earlier builds; building $target here"
  fi
  sleep "${POLL_SECONDS:-15}"
done
