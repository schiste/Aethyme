#!/usr/bin/env bash
# Tests wait-macos-smoke-proof.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/wait-macos-smoke-proof.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# Read n of the statuses of a commit answers with statuses.<commit>.<n>, or the
# newest file before it; a commit without files has no statuses.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
path="${*: -1}"
case "$path" in
  repos/o/r/releases\?*) cat "$STATE/releases" ;;
  repos/o/r/commits/*/statuses\?*)
    commit="${path#repos/o/r/commits/}"; commit="${commit%%/*}"
    echo x >>"$STATE/reads"
    n=$(($(wc -l <"$STATE/reads")))
    while [ "$n" -gt 0 ] && [ ! -f "$STATE/statuses.$commit.$n" ]; do n=$((n - 1)); done
    if [ "$n" = 0 ]; then echo '[]'; else cat "$STATE/statuses.$commit.$n"; fi ;;
  *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
STUB
chmod +x "$work/bin/gh"

sha=1111111111111111111111111111111111111111
printf 'archive\n' >"$work/a.tar.gz"
ours=$(shasum -a 256 "$work/a.tar.gz" | cut -d' ' -f1)
theirs=${ours//[0-4]/f}

# status <id> <state> <description> [context]
status() {
  jq -cn --argjson id "$1" --arg s "$2" --arg d "$3" --arg c "${4:-release/macos-smoke}" \
    '{id: $id, state: $s, description: $d, context: $c}'
}
# fixture <case> <asset digest>: a draft that holds the archive.
fixture() {
  mkdir "$work/$1"
  jq -n --arg d "sha256:$2" '[{tag_name: "v1.0.0", draft: true, assets: [{name: "a.tar.gz", digest: $d}]}]' >"$work/$1/releases"
}
# expect <case> <exit code> <text of the output> [seconds to wait]
expect() {
  local rc=0
  STATE="$work/$1" PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_SHA=$sha GITHUB_STEP_SUMMARY='' \
    WAIT_SECONDS="${4:-0}" POLL_SECONDS=0 GH_RETRY_ATTEMPTS=1 bash "$script" v1.0.0 "$work/a.tar.gz" >"$work/out" 2>&1 || rc=$?
  if [ "$rc" != "$2" ] || ! grep -qF -- "$3" "$work/out"; then
    echo "FAIL $1: exit $rc, wanted $2 and '$3'"; cat "$work/out"; exit 1
  fi
  echo "ok $1"
}

# Posted before the job started: the first read finds it.
fixture present "$ours"
echo "[$(status 1 success "sha256:$ours passed")]" >"$work/present/statuses.$sha.1"
expect present 0 "Proven: archive $ours"

# Posted while the job waits.
fixture arrives "$ours"
echo '[]' >"$work/arrives/statuses.$sha.1"
echo "[$(status 1 success "sha256:$ours passed")]" >"$work/arrives/statuses.$sha.3"
expect arrives 0 "Proven: archive $ours" 60

fixture absent "$ours"
expect absent 1 "has no release/macos-smoke status"
grep -qF "smoke-macos-release.sh 1.0.0" "$work/out" || { echo "FAIL: the error does not say how to supply the proof"; exit 1; }

fixture other-context "$ours"
echo "[$(status 1 success "sha256:$ours passed" release/other)]" >"$work/other-context/statuses.$sha.1"
expect other-context 1 "has no release/macos-smoke status"

fixture other-commit "$ours"
for ref in 2222222222222222222222222222222222222222 HEAD main v1.0.0; do
  echo "[$(status 1 success "sha256:$ours passed")]" >"$work/other-commit/statuses.$ref.1"
done
expect other-commit 1 "has no release/macos-smoke status"

fixture other-archive "$ours"
echo "[$(status 1 success "sha256:$theirs passed")]" >"$work/other-archive/statuses.$sha.1"
expect other-archive 1 "about another archive, $theirs"

# A failure of this archive ends the wait: the limit here would hang the test.
for state in failure error; do
  fixture "$state" "$ours"
  echo "[$(status 1 $state "sha256:$ours FAILED")]" >"$work/$state/statuses.$sha.1"
  expect "$state" 1 "reported as failed" 600
done

fixture pending "$ours"
echo "[$(status 1 pending "sha256:$ours")]" >"$work/pending/statuses.$sha.1"
expect pending 1 "not a success yet"

# The newest status counts, in whatever order GitHub lists them.
fixture failed-later "$ours"
echo "[$(status 8 success "sha256:$ours")][$(status 9 failure "sha256:$ours")]" >"$work/failed-later/statuses.$sha.1"
expect failed-later 1 "reported as failed"
fixture passed-later "$ours"
echo "[$(status 9 success "sha256:$ours")][$(status 8 failure "sha256:$ours")]" >"$work/passed-later/statuses.$sha.1"
expect passed-later 0 "Proven: archive $ours"

# No digest, a short one, a longer one, and two of them are no proof.
n=0
for text in "it works" "sha256:${ours%?}" "sha256:${ours}0" "$ours $theirs"; do
  n=$((n + 1))
  fixture "malformed-$n" "$ours"
  echo "[$(status 1 success "$text")]" >"$work/malformed-$n/statuses.$sha.1"
  expect "malformed-$n" 1 "names no single SHA-256"
done

fixture unreadable "$ours"
echo 'not json' >"$work/unreadable/statuses.$sha.1"
expect unreadable 1 "could not be read"

# The proven archive must be the one on the release.
fixture replaced-asset "$theirs"
echo "[$(status 1 success "sha256:$ours")]" >"$work/replaced-asset/statuses.$sha.1"
expect replaced-asset 1 "not the one that was proven"
fixture no-release "$ours"
echo '[]' >"$work/no-release/releases"
echo "[$(status 1 success "sha256:$ours")]" >"$work/no-release/statuses.$sha.1"
expect no-release 1 "there is no release for the tag"
echo "all passed"
