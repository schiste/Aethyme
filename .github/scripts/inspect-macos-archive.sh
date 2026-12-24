#!/usr/bin/env bash
# Checks an Apple Silicon release archive on a Mac that cannot run it. It proves
# what the files say, not that they work: the last lines name what is left for
# smoke-macos-release.sh, which release.yml requires before it publishes.
#
# usage: inspect-macos-archive.sh <archive.tar.gz> <version> <commit>
set -euo pipefail
archive="${1:?archive}"; version="${2:?version}"; commit="${3:?commit}"
scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fail() { echo "::error::$1" >&2; exit 1; }
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || fail "the commit must be a full SHA"

root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
bash "$scripts/unpack-release-archive.sh" "$archive" "$root"

# In a file, `--version` is two strings: "<version> (" and the commit.
version_text="(^|[^0-9.])${version//./\\.} \\("
for name in aethyme aethyme-engine-cli; do
  binary="$root/$name"
  archs="$(lipo -archs "$binary")"
  [ "$archs" = arm64 ] || fail "$name is built for $archs, not arm64"

  build="$(vtool -show-build "$binary")"
  platform="$(awk '$1 == "platform" { print $2 }' <<<"$build")"
  minos="$(awk '$1 == "minos" { print $2 }' <<<"$build")"
  [ "$platform" = MACOS ] || fail "$name is built for platform ${platform:-unknown}, not MACOS"
  # macOS 11.0 is the oldest version with Apple Silicon and the promised one.
  [ "$minos" = 11.0 ] || fail "$name needs macOS ${minos:-unknown}, not 11.0"

  codesign --verify --strict "$binary" || fail "$name has no valid code signature"

  [ "$(LC_ALL=C grep -a -c -E -- "$version_text" "$binary")" -ge 1 ] || fail "$name does not contain version $version"
  [ "$(LC_ALL=C grep -a -c -F -- "$commit" "$binary")" -ge 1 ] || fail "$name does not contain commit $commit"
  [ "$(LC_ALL=C grep -a -c -F -- "$commit-dirty" "$binary")" = 0 ] || fail "$name was built from modified sources"
  echo "$name: arm64, macOS $minos or newer, signature valid, contains $version and $commit"
done

left="NOT RUN HERE ($(uname -m) cannot run arm64): the --version output, the broker quick test and the graph refresh. release-macos publishes only after smoke-macos-release.sh ran them on an Apple Silicon Mac."
echo "::notice title=The Apple Silicon binaries were not run::$left"
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "$left" >> "$GITHUB_STEP_SUMMARY"
