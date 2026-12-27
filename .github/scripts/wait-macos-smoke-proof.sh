#!/usr/bin/env bash
# Waits until someone proved that the signed Apple Silicon archive runs.
#
# usage: wait-macos-smoke-proof.sh <tag> <archive.tar.gz>
#
# The free runner that builds the archive is an Intel Mac and cannot run it.
# The proof is a commit status on the tagged commit: context
# release/macos-smoke, state success, and a description with the SHA-256 of
# this very archive. smoke-macos-release.sh runs the archive on an Apple
# Silicon Mac and prints the command that posts it. The newest status of that
# context counts, whenever it was posted, so a rerun accepts an earlier proof.
#
# Exit 0 only when the proof names this archive and the release holds the same
# bytes. A failure reported for this archive ends the wait at once; anything
# else (no status, another archive, no digest) waits until WAIT_SECONDS
# (default 2700) and then fails. POLL_SECONDS (default 20) spaces the reads.
# Needs GITHUB_REPOSITORY, GITHUB_SHA (the tagged commit), gh and jq.
set -euo pipefail
tag="${1:?tag}"; archive="${2:?archive}"
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}"
scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=release-lib.sh
source "$scripts/release-lib.sh"

digest="$( (sha256sum "$archive" 2>/dev/null || shasum -a 256 "$archive") | cut -d' ' -f1)"
[[ "$digest" =~ ^[0-9a-f]{64}$ ]] || { echo "::error::could not hash $archive"; exit 1; }

how_to_prove() {
  echo "To prove it, on an Apple Silicon Mac, in a checkout of this repository:"
  echo "  1. .github/scripts/smoke-macos-release.sh ${tag#v}"
  echo "  2. run the command that it prints; it reports on commit $GITHUB_SHA"
  echo "  3. if this job has ended by then, rerun it by its id once the run is completed"
}

# "<state> <digest>" of the newest status of the context, "<state> none" when
# its description does not hold exactly one SHA-256, nothing without a status.
newest_proof() {
  local statuses
  statuses="$(gh_api_retry --paginate "repos/$GITHUB_REPOSITORY/commits/$GITHUB_SHA/statuses?per_page=100")" || return 1
  jq -rs '[.[][] | select(.context == "release/macos-smoke")] | max_by(.id) // empty
    | [(.description // "") | scan("(?<![0-9A-Za-z])[0-9a-f]{64}(?![0-9A-Za-z])")] as $digests
    | "\(.state) \(if ($digests | length) == 1 then $digests[0] else "none" end)"' <<<"$statuses"
}

echo "Waiting for proof that archive $digest runs on Apple Silicon."
how_to_prove
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || { echo "The release waits for proof that it runs:"; how_to_prove; } >> "$GITHUB_STEP_SUMMARY"

SECONDS=0
last=""
while :; do
  if ! proof="$(newest_proof)"; then
    reason="the statuses of commit $GITHUB_SHA could not be read"
  else
    case "$proof" in
      "success $digest") break ;;
      "failure $digest"|"error $digest")
        echo "::error::the smoke test of this archive was reported as failed; nothing is published"
        exit 1 ;;
      "") reason="commit $GITHUB_SHA has no release/macos-smoke status" ;;
      *" none") reason="the release/macos-smoke status names no single SHA-256" ;;
      *" $digest") reason="the release/macos-smoke status is not a success yet" ;;
      *) reason="the release/macos-smoke status is about another archive, ${proof#* }" ;;
    esac
  fi
  [ "$reason" = "$last" ] || echo "${SECONDS}s: $reason"
  last="$reason"
  if [ "$SECONDS" -ge "${WAIT_SECONDS:-2700}" ]; then
    echo "::error::no proof that archive $digest runs on Apple Silicon: $reason. Nothing is published; the draft stays."
    how_to_prove
    exit 1
  fi
  sleep "${POLL_SECONDS:-20}"
done

release="$(bash "$scripts/find-release.sh" "$tag")"
[ -n "$release" ] || { echo "::error::there is no release for the tag"; exit 1; }
asset_matches "$release" "$archive" || {
  echo "::error::the archive on the release is not the one that was proven, $digest"
  exit 1
}
echo "Proven: archive $digest ran on Apple Silicon, and the release holds it."
