#!/usr/bin/env bash
# Delete the Actions cache entries a newer key has superseded.
#
# usage: prune-superseded-caches.sh <key-prefix> <keep-key>
#
# Deletes every entry on refs/heads/main whose key starts with <key-prefix>
# (exact prefix, never a substring) except <keep-key>. The incremental caches
# embed a Cargo.lock hash that changes with every release, and restore-keys
# include it, so an entry of an older hash is never restored again; left alone
# they pile up past the repository's 10 GB limit and GitHub evicts the
# dependency caches instead.
#
# Never fatal: a cache API failure prints a warning and exits 0. If <keep-key>
# is not in the listing (the save failed or has not landed), nothing is
# deleted. DRY_RUN=1 prints what would be deleted and deletes nothing.
# KEEP_PREVIOUS=1 also keeps the newest entry whose lock hash differs from
# <keep-key>'s (the key is <prefix><lock hash>-<day>): the entry of the lock
# main had before its latest release. A pull request branched from that main
# restores it instead of rebuilding every workspace crate, and the entry costs
# one cache slot until the next release replaces it.
# Needs GH_TOKEN with `actions: write`, and GITHUB_REPOSITORY.
set -uo pipefail

prefix=${1:?key prefix}
keep=${2:?key to keep}
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY}
ref=refs/heads/main

[ -n "$prefix" ] && [[ "$keep" == "$prefix"* ]] || {
  echo "::warning::cache prune skipped: keep key does not start with the prefix"
  exit 0
}

usage() {
  gh api "repos/$repo/actions/cache/usage" \
    --jq '"\(.active_caches_count) entries, \(.active_caches_size_in_bytes) bytes"' 2>&1 || true
}

# The API's `key` filter is a prefix match; the jq filter re-checks it exactly.
if ! listing=$(gh api --paginate "repos/$repo/actions/caches?per_page=100&ref=$ref&key=$prefix" \
  --jq '.actions_caches[] | [.id, .size_in_bytes, .ref, .key, .created_at] | @tsv' 2>&1); then
  echo "::warning::cache prune skipped: could not list caches: $listing"
  exit 0
fi

echo "cache usage before: $(usage)"
saw_keep=0
deleted=0
freed=0
# Cache keys are <prefix><lock hash>-<day>.
lock_of() { local rest=${1#"$prefix"}; printf '%s' "${rest%-*}"; }
keep_lock=$(lock_of "$keep")
previous_id=""
previous_at=""
if [ "${KEEP_PREVIOUS:-0}" = 1 ]; then
  while IFS=$'\t' read -r id size entry_ref key created; do
    [ -n "${id:-}" ] && [ "$entry_ref" = "$ref" ] && [[ "$key" == "$prefix"* ]] || continue
    [ "$key" != "$keep" ] && [ "$(lock_of "$key")" != "$keep_lock" ] || continue
    if [[ "$created" > "$previous_at" ]]; then previous_id=$id; previous_at=$created; fi
  done <<<"$listing"
  [ -z "$previous_id" ] || echo "keeping the previous lock's entry (id $previous_id)"
fi
while IFS=$'\t' read -r id size entry_ref key created; do
  [ -n "${id:-}" ] || continue
  [ "$entry_ref" = "$ref" ] || continue
  [[ "$key" == "$prefix"* ]] || continue
  if [ "$key" = "$keep" ]; then
    saw_keep=1
    continue
  fi
  [ "$id" = "$previous_id" ] && continue
  printf '%s\t%s\t%s\n' "$id" "$size" "$key" >>"${TMPDIR:-/tmp}/prune.$$"
done <<<"$listing"

if [ "$saw_keep" -ne 1 ]; then
  echo "::warning::cache prune skipped: $keep is not cached on $ref"
  rm -f "${TMPDIR:-/tmp}/prune.$$"
  exit 0
fi

if [ -f "${TMPDIR:-/tmp}/prune.$$" ]; then
  while IFS=$'\t' read -r id size key; do
    if [ "${DRY_RUN:-0}" = 1 ]; then
      echo "would delete $key ($size bytes, id $id)"
    elif out=$(gh api -X DELETE "repos/$repo/actions/caches/$id" 2>&1); then
      echo "deleted $key ($size bytes, id $id)"
      deleted=$((deleted + 1))
      freed=$((freed + size))
    else
      echo "::warning::could not delete $key (id $id): $out"
    fi
  done <"${TMPDIR:-/tmp}/prune.$$"
  rm -f "${TMPDIR:-/tmp}/prune.$$"
fi

echo "kept $keep; deleted $deleted entries, $freed bytes"
echo "cache usage after: $(usage)"
exit 0
