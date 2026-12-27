#!/usr/bin/env bash
# Runs the binaries of a release archive on a machine that can: their version
# and source commit, the broker quick test, and a graph refresh.
#
# usage: smoke-release-archive.sh <archive.tar.gz> <version> <commit>
#
# build-release-target runs it for every target its runner can execute, and
# smoke-macos-release.sh runs it on an Apple Silicon Mac, so both prove the same.
set -euo pipefail
archive="${1:?archive}"; version="${2:?version}"; commit="${3:?commit}"
scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

smoke_root="$(mktemp -d)"
trap 'rm -rf "$smoke_root"' EXIT
bash "$scripts/unpack-release-archive.sh" "$archive" "$smoke_root"

for banner in "$("$smoke_root/aethyme" --version)" "$("$smoke_root/aethyme-engine-cli" --version)"; do
  echo "$banner"
  case "$banner" in
    "aethyme $version (build_revision=$commit build_commit=$commit) build_date="*Z) router=ok ;;
    "aethyme-engine-cli $version (build_revision=$commit build_commit=$commit) build_date="*Z) engine=ok ;;
    *) echo "::error::a binary does not report version $version from a clean build of $commit" >&2; exit 1 ;;
  esac
done
[ "${router:-}${engine:-}" = okok ] || { echo "::error::a binary reports the other one's name" >&2; exit 1; }

"$smoke_root/aethyme" broker quick-test
graph_repo="$smoke_root/graph-refresh"
git init --quiet --initial-branch=main "$graph_repo"
mkdir -p "$graph_repo/.aethyme"
printf '[graph]\nauthority="committed_fragments"\nrepository="release-smoke"\n' > "$graph_repo/.aethyme/config.toml"
printf '%s\n' "$version" > "$graph_repo/.aethyme/engine-version"
printf 'def release_smoke():\n    return True\n' > "$graph_repo/app.py"
git -C "$graph_repo" -c user.name='Aethyme Release' -c user.email='release@example.invalid' add -A
git -C "$graph_repo" -c user.name='Aethyme Release' -c user.email='release@example.invalid' commit --quiet -m fixture
"$smoke_root/aethyme" graph status --repo "$graph_repo" --json
plan_sha="$("$smoke_root/aethyme" graph refresh plan --repo "$graph_repo" --json | sed -n 's/.*"plan_sha256": "\([0-9a-f]*\)".*/\1/p')"
test "${#plan_sha}" = 64
"$smoke_root/aethyme" graph refresh execute --repo "$graph_repo" --confirm "$plan_sha"
test -f "$graph_repo/.aethyme/graph_store.redb"
echo "smoke passed: the archive's binaries ran on $(uname -s) $(uname -m)"
