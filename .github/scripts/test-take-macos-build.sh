#!/usr/bin/env bash
# Tests take-macos-build.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/take-macos-build.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# Read n of a run's status comes from status.<run>.<n>, or else from the last
# one there is; artifacts.<run> appears once the read named in ready.<run> came.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
case "$1 $2" in
  "workflow run") echo "$*" >>"$STATE/calls"; cp "$STATE/runs.after" "$STATE/runs"; exit 0 ;;
  "run cancel") echo "cancel $3" >>"$STATE/calls"; exit 0 ;;
  "run download") echo "download $3 $7" >>"$STATE/calls"; : >"$9/${FILE:-aethyme-v1.2.3-aarch64-apple-darwin.tar.gz}"; exit 0 ;;
esac
case "$2" in
  */workflows/*) file="$STATE/runs" ;;
  */artifacts\?*) run="${2%/artifacts*}"; run="${run##*/}"; file="$STATE/artifacts.$run"
    [ "$(cat "$STATE/reads" 2>/dev/null | wc -l)" -ge "$(cat "$STATE/ready.$run" 2>/dev/null || echo 0)" ] && [ -f "$file" ] || { file="$STATE/none"; echo '{"artifacts":[]}' >"$file"; } ;;
  *) run="${2##*/}"; echo x >>"$STATE/reads"; n=$(($(wc -l <"$STATE/reads")))
    while [ "$n" -gt 1 ] && [ ! -f "$STATE/status.$run.$n" ]; do n=$((n - 1)); done
    file="$STATE/status.$run.$n" ;;
esac
jq -r "$4" "$file"
STUB
chmod +x "$work/bin/gh"

sha=1111111111111111111111111111111111111111
run() { printf '{"id":%s,"status":"%s","head_sha":"%s","path":".github/workflows/%s","head_repository":{"full_name":"%s"}}' "$1" "$2" "${3:-$sha}" "${4:-release-macos-build.yml}" "${5:-o/r}"; }
artifact() { printf '{"id":%s,"name":"macos-archive-%s","created_at":"%s","expired":false}' "$@"; }
# take <case> <expected exit> <expected calls>
take() {
  export STATE="$work/$1"
  local code=0 calls
  touch "$STATE/calls"
  PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_SHA=$sha REF_NAME=v1.2.3 GITHUB_STEP_SUMMARY=/dev/null \
    DISPATCHED_FILE="$STATE/dispatched" POLL_SECONDS=0 MAX_ERRORS=3 \
    bash "$script" v1.2.3 "$STATE/out" >"$STATE/log" 2>&1 || code=$?
  calls="$(tr '\n' ';' <"$STATE/calls")"
  if [ "$code" != "$2" ] || [ "$calls" != "$3" ]; then
    echo "FAIL $1: exit $code (expected $2), calls '$calls' (expected '$3')"; cat "$STATE/log"; exit 1
  fi
  echo "ok $1"
}
dispatch="workflow run release-macos-build.yml --repo o/r --ref v1.2.3 -f version=1.2.3;"

# Nothing on this commit: one run is dispatched, its first archive is taken
# while the other machine still builds, and the run is cancelled.
mkdir "$work/dispatches"; cd "$work/dispatches"
echo "{\"workflow_runs\":[]}" >runs
echo "{\"workflow_runs\":[$(run 7 queued)]}" >runs.after
echo '{"status":"in_progress"}' >status.7.1
echo 3 >ready.7
echo "{\"artifacts\":[$(artifact 1 macos-15 2026-01-01T00:00:00Z)]}" >artifacts.7
take dispatches 0 "${dispatch}download 7 macos-archive-macos-15;cancel 7;"
[ "$(cat dispatched)" = 7 ] || { echo "FAIL: the dispatched run is not recorded"; exit 1; }

# A run started before the tag is used, and never recorded as this job's.
mkdir "$work/reuses"; cd "$work/reuses"
echo "{\"workflow_runs\":[$(run 5 in_progress)]}" >runs
echo '{"status":"in_progress"}' >status.5.1
echo 2 >ready.5
echo "{\"artifacts\":[$(artifact 1 macos-26-intel 2026-01-01T00:00:00Z)]}" >artifacts.5
take reuses 0 "download 5 macos-archive-macos-26-intel;cancel 5;"
[ ! -e dispatched ] || { echo "FAIL: a reused run is recorded"; exit 1; }

# A rerun takes the archive of the run it cancelled before, the older of two.
mkdir "$work/again"; cd "$work/again"
echo "{\"workflow_runs\":[$(run 5 completed),$(run 6 completed)]}" >runs
echo '{"status":"completed"}' >status.5.1
echo "{\"artifacts\":[$(artifact 2 macos-15 2026-01-01T00:09:00Z),$(artifact 1 macos-26-intel 2026-01-01T00:05:00Z)]}" >artifacts.5
take again 0 "download 5 macos-archive-macos-26-intel;"

# Runs on another commit, of another workflow or from a fork are not used.
mkdir "$work/foreign"; cd "$work/foreign"
echo "{\"workflow_runs\":[$(run 1 completed 2222222222222222222222222222222222222222),$(run 2 completed $sha other.yml),$(run 3 completed $sha release-macos-build.yml fork/r)]}" >runs
echo "{\"workflow_runs\":[$(run 7 queued)]}" >runs.after
for n in 1 2 3; do echo "{\"artifacts\":[$(artifact 1 macos-15 2026-01-01T00:00:00Z)]}" >artifacts.$n; done
echo '{"status":"completed"}' >status.7.1
echo "{\"artifacts\":[$(artifact 1 macos-15 2026-01-01T00:00:00Z)]}" >artifacts.7
take foreign 0 "${dispatch}download 7 macos-archive-macos-15;"

# An ended run without an archive is replaced; a new one without any fails.
mkdir "$work/fails"; cd "$work/fails"
echo "{\"workflow_runs\":[$(run 5 completed)]}" >runs
echo "{\"workflow_runs\":[$(run 5 completed),$(run 7 queued)]}" >runs.after
echo '{"status":"in_progress"}' >status.7.1
echo '{"status":"completed"}' >status.7.2
take fails 1 "$dispatch"
grep -q '::error::run 7 ended without an archive' log || { echo "FAIL: no reason given"; exit 1; }

# An archive of another version is refused.
mkdir "$work/version"; cd "$work/version"
echo "{\"workflow_runs\":[$(run 5 completed)]}" >runs
echo '{"status":"completed"}' >status.5.1
echo "{\"artifacts\":[$(artifact 1 macos-15 2026-01-01T00:00:00Z)]}" >artifacts.5
FILE=aethyme-v1.2.2-aarch64-apple-darwin.tar.gz take version 1 "download 5 macos-archive-macos-15;"

# A run that cannot be read ends with an error instead of looping.
mkdir "$work/unreadable"; cd "$work/unreadable"
echo "{\"workflow_runs\":[$(run 5 queued)]}" >runs
take unreadable 1 ""
echo "all passed"
