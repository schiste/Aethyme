#!/usr/bin/env bash
# Prints the commit that a release tag names, following an annotated tag.
#
# usage: release-tag-commit.sh vX.Y.Z
#
# Only plain release versions are accepted, so the tag is safe in an API path.
# Needs GITHUB_REPOSITORY, gh and jq.
set -euo pipefail
tag="${1:-}"
: "${GITHUB_REPOSITORY:?}"
# shellcheck source=release-lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/release-lib.sh"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "the tag must be vX.Y.Z" >&2; exit 1; }

object="$(gh_api_retry "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag")" || { echo "tag $tag does not exist" >&2; exit 1; }
type="$(jq -r .object.type <<<"$object")"; sha="$(jq -r .object.sha <<<"$object")"
if [ "$type" = tag ] && [[ "$sha" =~ ^[0-9a-f]{40}$ ]]; then
  object="$(gh_api_retry "repos/$GITHUB_REPOSITORY/git/tags/$sha")"
  type="$(jq -r .object.type <<<"$object")"; sha="$(jq -r .object.sha <<<"$object")"
fi
[ "$type" = commit ] && [[ "$sha" =~ ^[0-9a-f]{40}$ ]] || { echo "tag $tag does not name a commit" >&2; exit 1; }
echo "$sha"
