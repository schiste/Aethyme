#!/usr/bin/env bash
# Tests inspect-macos-archive.sh with stub `lipo`, `vtool` and `codesign`.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/inspect-macos-archive.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/pair"
commit=1111111111111111111111111111111111111111
# shellcheck disable=SC2016 # expanded by the stubs
{
  printf '#!/bin/sh\necho "${ARCHS:-arm64}"\n' >"$work/bin/lipo"
  printf '#!/bin/sh\nprintf " platform %%s\\n    minos %%s\\n" "${PLATFORM:-MACOS}" "${MINOS:-11.0}"\n' >"$work/bin/vtool"
  printf '#!/bin/sh\nexit "${UNSIGNED:-0}"\n' >"$work/bin/codesign"
}
chmod +x "$work/bin/"*

# expect <case> <exit code> <text of the output> <text in the binaries>
expect() {
  local rc=0 binary
  for binary in aethyme aethyme-engine-cli; do
    printf '\0%s\0' "$4" >"$work/pair/$binary"
    chmod +x "$work/pair/$binary"
  done
  tar -C "$work/pair" -czf "$work/a.tar.gz" aethyme aethyme-engine-cli
  PATH="$work/bin:$PATH" GITHUB_STEP_SUMMARY="$work/summary" \
    bash "$script" "$work/a.tar.gz" 1.0.0 "$commit" >"$work/out" 2>&1 || rc=$?
  if [ "$rc" != "$2" ] || ! grep -qF -- "$3" "$work/out"; then
    echo "FAIL $1: exit $rc, wanted $2 and '$3'"; cat "$work/out"; exit 1
  fi
  echo "ok $1"
}

good="BuildIdentity1.0.0 (build_revision=x $commit"
expect "a good archive" 0 "aethyme-engine-cli: arm64, macOS 11.0" "$good"
# What was not run is said in the log and in the run's summary.
for place in out summary; do
  grep -q "NOT RUN HERE.*--version.*quick test.*graph refresh" "$work/$place" || { echo "FAIL: $place hides what was not run"; exit 1; }
done
ARCHS="x86_64" expect "another architecture" 1 "built for x86_64, not arm64" "$good"
ARCHS="x86_64 arm64" expect "a universal binary" 1 "not arm64" "$good"
MINOS=12.0 expect "a newer minimum macOS" 1 "needs macOS 12.0, not 11.0" "$good"
MINOS=11.3 expect "a newer minor minimum" 1 "needs macOS 11.3, not 11.0" "$good"
PLATFORM=IOS expect "another platform" 1 "platform IOS, not MACOS" "$good"
UNSIGNED=1 expect "a broken signature" 1 "no valid code signature" "$good"
expect "another version" 1 "does not contain version 1.0.0" "BuildIdentity11.0.0 ( $commit"
expect "another commit" 1 "does not contain commit" "BuildIdentity1.0.0 (build_revision=x"
expect "modified sources" 1 "modified sources" "$good-dirty"
echo "all passed"
