#!/usr/bin/env bash
# Tests smoke-macos-release.sh, and the scripts it shares with the release
# build, against stub `gh`, `cosign` and `uname` and an archive of stub binaries.
set -euo pipefail

scripts="$(cd "$(dirname "$0")" && pwd)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/tmp"
commit=1111111111111111111111111111111111111111
name=aethyme-v1.0.0-aarch64-apple-darwin.tar.gz

cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
echo "$*" >>"$STATE/calls"
last="${*: -1}"
case "$*" in
  *repos/o/r/releases\?*) cat "$STATE/releases" ;;
  *repos/o/r/git/ref/tags/v1.0.0) echo '{"object":{"type":"tag","sha":"3333333333333333333333333333333333333333"}}' ;;
  *repos/o/r/git/tags/3333333333333333333333333333333333333333*) echo 1111111111111111111111111111111111111111 ;;
  *repos/o/r/releases/assets/*) cat "$STATE/asset.${last##*/}" ;;
  *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
STUB
# Accepts exactly the release workflow's signature for this tag and commit.
cat >"$work/bin/cosign" <<'STUB'
#!/usr/bin/env bash
want="--certificate-identity https://github.com/o/r/.github/workflows/release.yml@refs/tags/v1.0.0"
want="$want --certificate-oidc-issuer https://token.actions.githubusercontent.com"
want="$want --certificate-github-workflow-sha 1111111111111111111111111111111111111111"
[[ "$*" == "verify-blob --bundle "*" $want "* ]] && [ "$(cat "$3")" = good-signature ]
STUB
# shellcheck disable=SC2016 # expanded by the stub
printf '#!/bin/sh\n[ "$1" = -s ] && echo "${SYSTEM:-Darwin}" || echo "${MACHINE:-arm64}"\n' >"$work/bin/uname"
chmod +x "$work/bin/"*

# fixture <case> [quick-test exit code] [version] [commit]: a draft release.
# ODD names the one binary with that version and commit; without it, both.
fixture() {
  local dir="$work/$1" binary version source
  mkdir -p "$dir/pair"
  for binary in aethyme aethyme-engine-cli; do
    version="${3:-1.0.0}"; source="${4:-$commit}"
    if [ "${ODD:-$binary}" != "$binary" ]; then version=1.0.0; source=$commit; fi
    cat >"$dir/pair/$binary" <<PAIR
#!/bin/sh
case "\$*" in
  --version) echo "$binary $version (build_revision=$source build_commit=$source) build_date=2026-12-24T00:00:00Z" ;;
  "broker quick-test") echo "home \$HOME token \${GH_TOKEN:-none}"; exit ${2:-0} ;;
  "graph refresh plan"*) echo '"plan_sha256": "$(printf '%064d' 7)"' ;;
  "graph refresh execute"*) touch "\$5/.aethyme/graph_store.redb" ;;
esac
PAIR
    chmod +x "$dir/pair/$binary"
  done
  tar -C "$dir/pair" -czf "$dir/asset.1" aethyme aethyme-engine-cli
  echo good-signature >"$dir/asset.2"
  digest=$(shasum -a 256 "$dir/asset.1" | cut -d' ' -f1)
  echo "$digest  $name" >"$dir/asset.3"
  jq -n --arg n "$name" --arg d "sha256:$digest" '[{tag_name: "v1.0.0", draft: true, assets: [
    {id: 1, name: $n, digest: $d}, {id: 2, name: ($n + ".sigstore.json")}, {id: 3, name: "SHA256SUMS.macos"}]}]' >"$dir/releases"
}
# expect <case> <exit code> <text of the output> [report]: `report` when the
# smoke test ran; without it, no command that reports a result may be printed.
expect() {
  local rc=0
  STATE="$work/$1" PATH="$work/bin:$PATH" TMPDIR="$work/tmp" GITHUB_REPOSITORY=o/r GH_TOKEN=secret GH_RETRY_ATTEMPTS=1 \
    bash "$scripts/smoke-macos-release.sh" "${VERSION:-1.0.0}" >"$work/out" 2>&1 || rc=$?
  if [ "$rc" != "$2" ] || ! grep -qF -- "$3" "$work/out"; then
    echo "FAIL $1: exit $rc, wanted $2 and '$3'"; cat "$work/out"; exit 1
  fi
  if [ "${4:-}" != report ] && grep -q 'state=' "$work/out"; then
    echo "FAIL $1: a report is offered"; cat "$work/out"; exit 1
  fi
  [ -z "$(ls -A "$work/tmp")" ] || { echo "FAIL $1: the temporary directory was left behind"; exit 1; }
  ! grep -qE -- '-X|--method|POST|PATCH|DELETE' "$work/$1/calls" 2>/dev/null || { echo "FAIL $1: it wrote to GitHub"; exit 1; }
  echo "ok $1"
}

fixture passes
expect passes 0 "gh api -X POST repos/o/r/statuses/$commit -f state=success -f context=release/macos-smoke -f description='sha256:$digest passed on Apple Silicon (v1.0.0)'" report
grep -q "home $work/tmp/.* token none" "$work/out" || { echo "FAIL: the binaries saw this user's home or token"; exit 1; }
VERSION=v1.0.0 expect passes 0 "result:  passed" report

fixture broken 1
expect broken 1 "-f state=failure -f context=release/macos-smoke -f description='sha256:$digest FAILED" report
for odd in aethyme aethyme-engine-cli; do
  ODD=$odd fixture "version-$odd" 0 1.0.1
  expect "version-$odd" 1 "-f state=failure" report
  ODD=$odd fixture "dirty-$odd" 0 1.0.0 "$commit-dirty"
  expect "dirty-$odd" 1 "-f state=failure" report
done

fixture intel-mac
MACHINE=x86_64 expect intel-mac 1 "needs an Apple Silicon Mac"
fixture linux
SYSTEM=Linux expect linux 1 "needs an Apple Silicon Mac"

fixture no-draft
echo '[]' >"$work/no-draft/releases"
expect no-draft 1 "there is no draft release for v1.0.0"
fixture published
sed 's/"draft": true/"draft": false/' "$work/published/releases" >"$work/r" && mv "$work/r" "$work/published/releases"
expect published 1 "already published"
fixture incomplete
jq '.[0].assets |= map(select(.id != 2))' "$work/incomplete/releases" >"$work/r" && mv "$work/r" "$work/incomplete/releases"
expect incomplete 1 "no single asset $name.sigstore.json"

fixture other-checksum
echo "${digest//[0-4]/f}  $name" >"$work/other-checksum/asset.3"
expect other-checksum 1 "does not match SHA256SUMS.macos"
fixture other-digest
sed "s/$digest/${digest//[0-4]/f}/" "$work/other-digest/releases" >"$work/r" && mv "$work/r" "$work/other-digest/releases"
expect other-digest 1 "does not match the digest that GitHub reports"
fixture unsigned
echo other >"$work/unsigned/asset.2"
expect unsigned 1 "did not sign this archive"

mkdir "$work/bad-version"
# shellcheck disable=SC2016 # the text must reach the script as it is
for version in v 1.0 '1.0.0;id' '1.0.0/../x' '$(id)'; do
  VERSION="$version" expect bad-version 1 "usage:"
done

# Only a regular aethyme and aethyme-engine-cli are ever unpacked.
mkdir "$work/pack" "$work/unpacked"
echo x >"$work/pack/aethyme"; echo x >"$work/pack/extra"
ln -s /etc/passwd "$work/pack/aethyme-engine-cli"
chmod +x "$work/pack/aethyme"
tar -C "$work/pack" -czf "$work/link.tar.gz" aethyme aethyme-engine-cli
rm "$work/pack/aethyme-engine-cli"
cp "$work/pack/aethyme" "$work/pack/aethyme-engine-cli"
tar -C "$work/pack" -czf "$work/extra.tar.gz" aethyme aethyme-engine-cli extra
for archive in link extra; do
  if bash "$scripts/unpack-release-archive.sh" "$work/$archive.tar.gz" "$work/unpacked" 2>/dev/null; then
    echo "FAIL: the $archive archive was unpacked"; exit 1
  fi
  [ -z "$(ls -A "$work/unpacked")" ] || { echo "FAIL: the $archive archive left files"; exit 1; }
done
echo "all passed"
