#!/usr/bin/env bash
# Keep only the newest entry of every rust-cache family on refs/heads/main.
#
# rust-cache names an entry `v0-rust-<shared key>-<os>-<arch>-<env hash>-<lock
# hash>` and restores the newest one that matches all but the lock hash. After
# a release has saved entries for the new lockfile, the older ones are never
# chosen again, but they count towards the repository's 10 GB, and GitHub then
# evicts entries still in use (2026-12-28: 9.9 GB, 2 GB of it superseded).
#
# Never fatal: a cache API failure prints a warning and exits 0. DRY_RUN=1
# prints what would be deleted and deletes nothing.
# Needs GH_TOKEN with `actions: write`, and GITHUB_REPOSITORY.
set -uo pipefail

repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY}
ref=refs/heads/main
if ! listing=$(gh api --paginate "repos/$repo/actions/caches?per_page=100&ref=$ref&key=v0-rust-" \
  --jq '.actions_caches[] | [.created_at, .id, .size_in_bytes, .ref, .key] | @tsv' 2>&1); then
  echo "::warning::cache prune skipped: could not list caches: $listing"
  exit 0
fi

freed=0
seen=$'\n'
# Newest first: the first entry of a family stays.
while IFS=$'\t' read -r _ id size entry_ref key; do
  [ "${entry_ref:-}" = "$ref" ] && [[ "$key" == v0-rust-*-* ]] || continue
  family=${key%-*}
  if [[ "$seen" != *$'\n'"$family"$'\n'* ]]; then
    seen+="$family"$'\n'
    continue
  fi
  if [ "${DRY_RUN:-0}" = 1 ]; then
    echo "would delete $key ($size bytes, id $id)"
  elif out=$(gh api -X DELETE "repos/$repo/actions/caches/$id" 2>&1); then
    echo "deleted $key ($size bytes, id $id)"
  else
    echo "::warning::could not delete $key (id $id): $out"
    continue
  fi
  freed=$((freed + size))
done < <(printf '%s\n' "$listing" | LC_ALL=C sort -r)
echo "superseded: $((freed / 1048576)) MiB"
exit 0
