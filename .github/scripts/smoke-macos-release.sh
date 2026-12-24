#!/usr/bin/env bash
# Runs a drafted Apple Silicon release on this Mac and prints the command that
# reports the result. release.yml publishes nothing before that report.
#
# usage: smoke-macos-release.sh <version>
#
# Run it while the job "Publish the macOS release" waits for proof. It downloads
# the archive of the draft into a private temporary directory, checks its
# SHA-256 and that release.yml signed it for this tag and commit, and runs the
# smoke test that the builds of the other targets run. It installs nothing,
# writes nothing to GitHub and removes its directory.
# Needs gh (with write access, or drafts are invisible), jq, git and cosign 3.
set -euo pipefail
umask 077
fail() { echo "smoke-macos-release: $1" >&2; exit 1; }

version="${1:-}"
version="${version#v}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || fail "usage: smoke-macos-release.sh <version>"
[ "$(uname -s) $(uname -m)" = "Darwin arm64" ] || fail "this needs an Apple Silicon Mac and a native shell; this is $(uname -s) $(uname -m)"
for tool in gh jq git cosign; do
  command -v "$tool" >/dev/null || fail "$tool is not on PATH"
done

tag="v$version"
export GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-schiste/Aethyme}"
scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=release-lib.sh
source "$scripts/release-lib.sh"

# The commit of the tag; an annotated tag points at a tag object first.
ref="$(gh_api_retry "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag")" || fail "tag $tag does not exist"
commit="$(jq -r .object.sha <<<"$ref")"
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || fail "tag $tag has no valid object"
if [ "$(jq -r .object.type <<<"$ref")" = tag ]; then
  commit="$(gh_api_retry "repos/$GITHUB_REPOSITORY/git/tags/$commit" --jq 'select(.object.type == "commit") | .object.sha')"
fi
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || fail "tag $tag does not name a commit"

release="$(bash "$scripts/find-release.sh" "$tag")"
[ -n "$release" ] || fail "there is no draft release for $tag yet; wait for the step that waits for proof"
[ "$(jq -r .draft <<<"$release")" = true ] || fail "$tag is already published; there is nothing left to prove"

work="$(mktemp -d "${TMPDIR:-/tmp}/aethyme-macos-smoke.XXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/download" "$work/home" "$work/tmp"
archive="aethyme-$tag-aarch64-apple-darwin.tar.gz"
for name in "$archive" "$archive.sigstore.json" SHA256SUMS.macos; do
  id="$(jq -r --arg n "$name" '[.assets[] | select(.name == $n) | .id] | if length == 1 then .[0] else empty end' <<<"$release")"
  [[ "$id" =~ ^[0-9]+$ ]] || fail "the draft has no single asset $name; wait for the step that waits for proof"
  gh api -H "Accept: application/octet-stream" "repos/$GITHUB_REPOSITORY/releases/assets/$id" > "$work/download/$name"
done

digest="$(shasum -a 256 "$work/download/$archive" | cut -d' ' -f1)"
[ "$(cat "$work/download/SHA256SUMS.macos")" = "$digest  $archive" ] || fail "the archive does not match SHA256SUMS.macos"
asset_matches "$release" "$work/download/$archive" || fail "the archive does not match the digest that GitHub reports"
# As install.sh checks the manifest, and bound to the tagged commit as well.
cosign verify-blob \
  --bundle "$work/download/$archive.sigstore.json" \
  --certificate-identity "https://github.com/$GITHUB_REPOSITORY/.github/workflows/release.yml@refs/tags/$tag" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-github-workflow-sha "$commit" \
  "$work/download/$archive" || fail "release.yml did not sign this archive for $tag at $commit"

# A home and a PATH of its own: this user's configuration, hooks, tokens and
# tool wrappers neither change the result nor are changed by it.
state=success; verdict=passed
env -i HOME="$work/home" TMPDIR="$work/tmp" PATH=/usr/bin:/bin:/usr/sbin:/sbin LANG=en_US.UTF-8 \
  /bin/bash "$scripts/smoke-release-archive.sh" "$work/download/$archive" "$version" "$commit" || { state=failure; verdict=FAILED; }

echo
echo "archive: $archive"
echo "sha256:  $digest"
echo "result:  $verdict on $(uname -s) $(uname -m)"
echo "Nothing was reported to GitHub. The release operator reports it with:"
echo "  gh api -X POST repos/$GITHUB_REPOSITORY/statuses/$commit -f state=$state -f context=release/macos-smoke -f description='sha256:$digest $verdict on Apple Silicon ($tag)'"
[ "$state" = success ]
