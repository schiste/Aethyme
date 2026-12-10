# Sourced by release.yml steps and find-release.sh. Needs `jq` and `gh`, and
# `sha256sum` or `shasum`.
#
# gh_api_retry <gh api args...>: `gh api`, retried up to GH_RETRY_ATTEMPTS
# (default 4) times with a doubling backoff (GH_RETRY_DELAY seconds, default 2)
# when GitHub answers with an empty body, a 5xx, a 429 or a dropped connection
# (0.8.240's draft-release step died on `unexpected end of JSON input`). Any
# other failure, a 4xx included, is final and keeps its stderr. Only for calls
# that are safe to repeat: a POST that may have succeeded goes through
# create_draft_release, which looks before it repeats. gh_api_retry_empty_ok is
# the same for calls whose success has no body (a DELETE, an asset upload).
_gh_api_retry() {
  local require_body="$1" attempts="${GH_RETRY_ATTEMPTS:-4}" delay="${GH_RETRY_DELAY:-2}" i out rc err_file err
  shift
  err_file="$(mktemp)"
  for i in $(seq 1 "$attempts"); do
    rc=0
    out="$(gh api "$@" 2>"$err_file")" || rc=$?
    err="$(cat "$err_file")"
    if [ "$rc" = 0 ] && { [ "$require_body" != 1 ] || [ -n "$out" ]; }; then
      rm -f "$err_file"
      [ -z "$out" ] || printf '%s\n' "$out"
      return 0
    fi
    if [ "$rc" != 0 ] && ! _gh_error_is_transient "$err"; then
      rm -f "$err_file"
      printf '%s\n' "$err" >&2
      return "$rc"
    fi
    echo "gh api: transient failure (attempt $i of $attempts): ${err:-empty response body}" >&2
    [ "$i" = "$attempts" ] || sleep "$((delay << (i - 1)))"
  done
  rm -f "$err_file"
  echo "gh api: still failing after $attempts attempts" >&2
  [ "$rc" != 0 ] || rc=1
  return "$rc"
}
gh_api_retry() { _gh_api_retry 1 "$@"; }
gh_api_retry_empty_ok() { _gh_api_retry 0 "$@"; }

_gh_error_is_transient() {
  case "$1" in
    *"HTTP 5"[0-9][0-9]*|*"HTTP 429"*|*"unexpected end of JSON"*|*EOF*|*"timed out"*|*timeout*|*"connection reset"*|*"connection refused"*|*"TLS handshake"*|*"no such host"*) return 0 ;;
  esac
  return 1
}

# create_draft_release <tag> <prerelease true|false> <notes-file>: creates the
# draft through the API with the tag and the tagged commit named explicitly and
# prints the created release JSON. A POST that fails or answers with an empty
# body may still have created the draft, so before each repeat the releases are
# searched by tag and an existing release is printed instead: a retry never
# makes a second draft. Needs GITHUB_REPOSITORY and GITHUB_SHA.
create_draft_release() {
  local tag="$1" prerelease="$2" notes="$3" attempts="${GH_RETRY_ATTEMPTS:-4}" delay="${GH_RETRY_DELAY:-2}" i created rc existing err_file err
  err_file="$(mktemp)"
  for i in $(seq 1 "$attempts"); do
    rc=0
    created="$(gh api --method POST "repos/$GITHUB_REPOSITORY/releases" \
      -f tag_name="$tag" -f target_commitish="$GITHUB_SHA" -f name="$tag" \
      -F body=@"$notes" -F draft=true -F prerelease="$prerelease" -f make_latest=false 2>"$err_file")" || rc=$?
    err="$(cat "$err_file")"
    if [ "$rc" = 0 ] && [ -n "$created" ]; then
      rm -f "$err_file"
      printf '%s\n' "$created"
      return 0
    fi
    # A refusal (401, 403, 422...) is final: nothing was created, nothing to
    # look for, and no reason to wait.
    if [ "$rc" != 0 ] && ! _gh_error_is_transient "$err"; then
      rm -f "$err_file"
      printf '%s\n' "$err" >&2
      return "$rc"
    fi
    echo "create_draft_release: POST failed or returned no body (attempt $i of $attempts, exit $rc)" >&2
    # The list lags a create by seconds, so wait for it before concluding the
    # POST created nothing.
    existing="$(find_release_settled "$tag")"
    if [ -n "$existing" ]; then
      echo "create_draft_release: the release for $tag exists already; not creating another" >&2
      printf '%s\n' "$existing"
      return 0
    fi
    [ "$i" = "$attempts" ] || sleep "$((delay << (i - 1)))"
  done
  rm -f "$err_file"
  echo "::error::could not create the draft release for $tag after $attempts attempts" >&2
  return 1
}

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
  for i in $(seq 1 "${FIND_RELEASE_TRIES:-20}"); do
    release="$(bash .github/scripts/find-release.sh "$tag")"
    if [ -n "$release" ] && { [ -z "$want" ] || [ "$(jq '.assets | length' <<<"$release")" = "$want" ]; }; then
      printf '%s\n' "$release"
      return 0
    fi
    sleep "${FIND_RELEASE_PAUSE:-3}"
  done
  printf '%s\n' "$release"
}

# ensure_draft_tag <release-id> <tag>: the draft carries the tag on the tagged
# commit, read back by id (strongly consistent, unlike the releases list).
ensure_draft_tag() {
  local id="$1" tag="$2" got
  got="$(gh_api_retry "repos/$GITHUB_REPOSITORY/releases/$id" --jq .tag_name)"
  if [ "$got" != "$tag" ]; then
    gh_api_retry --method PATCH "repos/$GITHUB_REPOSITORY/releases/$id" \
      -f tag_name="$tag" -f target_commitish="$GITHUB_SHA" >/dev/null
    got="$(gh_api_retry "repos/$GITHUB_REPOSITORY/releases/$id" --jq .tag_name)"
  fi
  [ "$got" = "$tag" ] || { echo "::error::release $id carries tag $got, not $tag" >&2; return 1; }
}
