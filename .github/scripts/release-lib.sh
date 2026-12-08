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
