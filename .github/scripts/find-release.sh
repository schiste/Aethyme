#!/usr/bin/env bash
# Prints the one GitHub release (draft or published) whose tag is $1 as JSON,
# or nothing when there is none. More than one is an error: two drafts for a
# tag must never be mistaken for a published release. A draft GitHub lists as
# `untagged-...` counts when its name is the tag (seen on 0.8.234).
#
# Environment: GITHUB_REPOSITORY; `gh` and `jq` on PATH. The tag goes to jq as
# an argument, never into the program text.
set -euo pipefail
# shellcheck source=release-lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/release-lib.sh"
tag="${1:?tag}"
: "${GITHUB_REPOSITORY:?}"
matches="$(gh_api_retry --paginate "repos/$GITHUB_REPOSITORY/releases?per_page=100" | jq -s --arg tag "$tag" '[.[][] | select(.tag_name == $tag or (.draft and .name == $tag and (.tag_name | startswith("untagged-"))))]')"
count="$(jq length <<<"$matches")"
if [ "$count" -gt 1 ]; then
  echo "find-release: $count releases (drafts included) carry the tag $tag; delete the extra ones" >&2
  exit 1
fi
if [ "$count" = 1 ]; then
  jq '.[0]' <<<"$matches"
fi
