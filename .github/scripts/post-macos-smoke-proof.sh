#!/usr/bin/env bash
# Posts the result of smoke-macos-release.sh as the commit status that
# wait-macos-smoke-proof.sh reads. release-macos-proof.yml runs it.
#
# usage: post-macos-smoke-proof.sh <version> <digest> <success|failure>
#
# It can post one context, on the commit of a release tag, and nothing else.
# Needs GITHUB_REPOSITORY, jq and gh with `statuses: write`.
set -euo pipefail
version="${1:-}"; digest="${2:-}"; result="${3:-}"
fail() { echo "::error::$1"; exit 1; }
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "the version must be X.Y.Z"
[[ "$digest" =~ ^[0-9a-f]{64}$ ]] || fail "the digest must be 64 lowercase hexadecimal digits"
case "$result" in
  success) verdict=passed ;;
  failure) verdict=FAILED ;;
  *) fail "the result must be success or failure" ;;
esac

commit="$(bash "$(dirname "${BASH_SOURCE[0]}")/release-tag-commit.sh" "v$version")" || fail "v$version has no commit"
gh api -X POST "repos/${GITHUB_REPOSITORY:?}/statuses/$commit" -f state="$result" -f context=release/macos-smoke \
  -f description="sha256:$digest $verdict on Apple Silicon (v$version)" --silent
echo "Reported on $commit: archive $digest $verdict on Apple Silicon."
