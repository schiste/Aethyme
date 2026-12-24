#!/usr/bin/env bash
# Release provenance gate, run by release.yml before anything is signed.
#
# Environment: GITHUB_REPOSITORY, SHA (the tagged commit), TAG (vX.Y.Z); `gh`
# and `jq` on PATH; a full-history checkout with `origin/main`.
#
# A tagged commit is releasable when its tag version is the workspace version
# at that commit AND either
#   * it is the head of a pull request into main that (a) is from a branch of
#     this repository (no fork) named agent/prepare-release-v*, (b) is open or
#     merged (a merged one must have been merged with a merge commit whose
#     second parent is the tagged commit), and (c) changes nothing but the
#     release files: relative to its base (the merge base with main, or the
#     merge base of the merge commit's first parent and the tagged commit) only the allowed paths differ, and in
#     Cargo.toml and Cargo.lock only workspace-crate `version = ` lines; or
#   * it is on the first-parent history of main and no pull request at all is
#     associated with it.
# Fixes land on main first; the release branch is then re-prepared on main.
set -euo pipefail
: "${GITHUB_REPOSITORY:?}" "${SHA:?}" "${TAG:?}"
fail() { echo "release provenance: $*" >&2; exit 1; }

ALLOWED='packages/aethyme/rust/Cargo.toml
packages/aethyme/rust/Cargo.lock
CHANGELOG.md
UPGRADING.md
.aethyme/engine-version
.aethyme/generated/onboarding.json
.aethyme/generated/act-starter.json
AGENTS.md
CLAUDE.md
.claude/skills/repo-onboarding/SKILL.md
.codex/skills/repo-onboarding/SKILL.md'

workspace="$(git show "$SHA:packages/aethyme/rust/Cargo.toml" | sed -n 's/^version = "\(.*\)"/\1/p' | head -n 1)"
[ -n "$workspace" ] && [ "v$workspace" = "$TAG" ] || fail "tag $TAG is not the workspace version v${workspace:-?} at $SHA"

pulls="$(gh api "repos/$GITHUB_REPOSITORY/commits/$SHA/pulls")"
match="$(jq -r --arg sha "$SHA" --arg repo "$GITHUB_REPOSITORY" '
  [.[] | select(.base.ref == "main"
      and .head.sha == $sha
      and .head.repo.full_name == $repo
      and (.head.ref | test("^agent/prepare-release-v[0-9][0-9a-z-]*$"))
      and (.state == "open" or .merged_at != null))]
  | first // empty
  | "\(if .merged_at != null then "merged" else "open" end) \(.merge_commit_sha // "-")"' <<<"$pulls")"

if [ -z "$match" ]; then
  # On main means on its first-parent history: a commit that main only
  # contains through a merged branch (an unreviewed intermediate commit of a
  # release pull request, say) is not reviewed source. And a commit that any
  # pull request is associated with is refused here: it either is the release
  # branch head (handled above, with its content checks) or it is not.
  # No `grep -q` here: it exits at the first match, rev-list then dies of
  # SIGPIPE, and pipefail turns that into "not found" on a long history.
  if git rev-list --first-parent origin/main | grep -xF -- "$SHA" >/dev/null; then
    associated="$(jq 'length' <<<"$pulls")"
    [ "$associated" = 0 ] || fail "$SHA is on main but $associated pull request(s) are associated with it and none is an open or merged release pull request from this repository headed by it"
    echo "release provenance: $SHA is on main"
    exit 0
  fi
  fail "$SHA is not on the first-parent history of main and is not the head of an open or merged agent/prepare-release-v* pull request into main from this repository"
fi

state="${match%% *}"
merge_sha="${match#* }"
if [ "$state" = merged ]; then
  [ "$merge_sha" != - ] || fail "merged pull request without a merge commit"
  parents="$(git rev-list --parents -n 1 "$merge_sha")" || fail "merge commit $merge_sha is not in this checkout"
  # shellcheck disable=SC2086
  set -- $parents
  [ "$#" = 3 ] && [ "$3" = "$SHA" ] || fail "release pull requests merge with a merge commit whose second parent is the tagged commit; $merge_sha is not one"
  base="$(git merge-base "$merge_sha^1" "$SHA" || true)"
  [ -n "$base" ] || fail "$SHA shares no history with the first parent of $merge_sha"
else
  base="$(git merge-base origin/main "$SHA" || true)"
  [ -n "$base" ] || fail "$SHA shares no history with main"
fi

# Here-strings, not pipes, into `grep -q`: it exits at the first match, the
# writer can then die of SIGPIPE, and pipefail reads that as "no match". That
# refuses an allowed file (v0.8.288) or skips a content check below.
changed="$(git diff --no-renames --name-only "$base" "$SHA")"
while IFS= read -r path; do
  [ -n "$path" ] || continue
  grep -qxF -- "$path" <<<"$ALLOWED" || fail "release branch changes $path, which is not a release file; land it on main first"
done <<<"$changed"

if grep -qxF 'packages/aethyme/rust/Cargo.toml' <<<"$changed"; then
  bad="$(git diff --no-renames -U0 "$base" "$SHA" -- packages/aethyme/rust/Cargo.toml | grep '^[-+]' | grep -v '^\(+++\|---\)' | grep -v '^[-+]version = "[^"]*"$' || true)"
  [ -z "$bad" ] || fail "Cargo.toml changes more than the version line: $bad"
fi
if grep -qxF 'packages/aethyme/rust/Cargo.lock' <<<"$changed"; then
  git diff --no-renames -U1 "$base" "$SHA" -- packages/aethyme/rust/Cargo.lock | awk '
    /^(diff|index|---|\+\+\+)/ { next }
    /^@@/ { name = ""; next }
    { c = substr($0, 1, 1); t = substr($0, 2)
      if (t ~ /^name = "/) name = t
      if ((c == "+" || c == "-") && (t !~ /^version = "/ || name !~ /^name = "aethyme-/)) { print "Cargo.lock changes more than workspace-crate versions: " $0; bad = 1 } }
    END { exit bad }' >&2 || fail "Cargo.lock change is not limited to workspace-crate versions"
fi
echo "release provenance: $SHA is a release branch head ($state); changed files: $(printf '%s' "$changed" | tr '\n' ' ')"
