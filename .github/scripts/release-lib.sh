# Sourced by release.yml steps. Needs `jq`, and `sha256sum` or `shasum`.
#
# asset_matches <release-json> <local-file>: the release has an asset named
# like the file whose digest (when the API reports one) or size equals the
# file's.
asset_matches() {
  local release="$1" file="$2" name digest local_digest
  name="$(basename "$file")"
  [ -f "$file" ] || return 1
  digest="$(jq -r --arg n "$name" '[.assets[] | select(.name == $n) | .digest // empty] | first // empty' <<<"$release")"
  if [ -z "$digest" ] && [ "${name%.tar.gz}" != "$name" ]; then
    # Fail closed: an archive is compared by digest or not at all.
    echo "asset_matches: the release API reports no digest for $name" >&2
    return 1
  fi
  if [ -n "$digest" ]; then
    local_digest="$( (sha256sum "$file" 2>/dev/null || shasum -a 256 "$file") | cut -d' ' -f1)"
    [ "$digest" = "sha256:$local_digest" ]
  else
    [ "$(jq -r --arg n "$name" '[.assets[] | select(.name == $n) | .size] | first // empty' <<<"$release")" = "$(wc -c <"$file" | tr -d ' ')" ]
  fi
}

# find_release_settled <tag> [asset-count]: find-release.sh, retried for up to
# a minute until the release is listed (and, with a count, lists that many
# assets). The releases list lags a create or an upload by a few seconds:
# 0.8.234's first macOS publish found no release right after creating it.
find_release_settled() {
  local tag="$1" want="${2:-}" release="" i
  for i in $(seq 1 20); do
    release="$(bash .github/scripts/find-release.sh "$tag")"
    if [ -n "$release" ] && { [ -z "$want" ] || [ "$(jq '.assets | length' <<<"$release")" = "$want" ]; }; then
      printf '%s\n' "$release"
      return 0
    fi
    sleep 3
  done
  printf '%s\n' "$release"
}

# ensure_draft_tag <release-id> <tag>: the draft carries the tag on the tagged
# commit, read back by id (strongly consistent, unlike the releases list).
ensure_draft_tag() {
  local id="$1" tag="$2" got
  got="$(gh api "repos/$GITHUB_REPOSITORY/releases/$id" --jq .tag_name)"
  if [ "$got" != "$tag" ]; then
    gh api --method PATCH "repos/$GITHUB_REPOSITORY/releases/$id" \
      -f tag_name="$tag" -f target_commitish="$GITHUB_SHA" >/dev/null
    got="$(gh api "repos/$GITHUB_REPOSITORY/releases/$id" --jq .tag_name)"
  fi
  [ "$got" = "$tag" ] || { echo "::error::release $id carries tag $got, not $tag" >&2; return 1; }
}
