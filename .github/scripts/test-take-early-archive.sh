#!/usr/bin/env bash
# Tests take-early-archive.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/take-early-archive.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# Read n of the run list comes from runs.<n>, or else from the last one there is.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
if [ "$1 $2" = "run download" ]; then
  echo "download $3 $7" >>"$STATE/calls"
  [ ! -e "$STATE/refuse" ] || exit 1
  case "$7" in release-helpers) echo x >"$9/release-helpers.tar.gz" ;; *) echo x >"$9/${FILE:-aethyme-v1.2.3-t-linux.tar.gz}" ;; esac
  exit 0
fi
case "$2" in
  */workflows/*) echo x >>"$STATE/reads"; n=$(($(wc -l <"$STATE/reads")))
    while [ "$n" -gt 1 ] && [ ! -f "$STATE/runs.$n" ]; do n=$((n - 1)); done; file="$STATE/runs.$n" ;;
  *) run="${2%/artifacts*}"; file="$STATE/artifacts.${run##*/}.$(($(wc -l <"$STATE/reads")))"
    [ -f "$file" ] || file="$STATE/artifacts.${run##*/}" ;;
esac
[ -f "$file" ] || exit 1
jq -r "$4" "$file"
STUB
chmod +x "$work/bin/gh"

sha=1111111111111111111111111111111111111111
run() { printf '{"id":%s,"status":"%s","head_sha":"%s","event":"%s","path":".github/workflows/%s","head_repository":{"full_name":"%s"}}' "$1" "$2" "${3:-$sha}" "${4:-workflow_dispatch}" "${5:-release.yml}" "${6:-o/r}"; }
artifact() { printf '{"name":"%s","expired":%s}' "$1" "${2:-false}"; }
# take <case> <target> <expected answer> <expected downloads>
take() {
  export STATE="$work/$1"
  local calls
  touch "$STATE/calls"; : >"$STATE/output"
  PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_SHA=$sha GITHUB_OUTPUT="$STATE/output" \
    POLL_SECONDS=0 MAX_ERRORS=3 bash "$script" v1.2.3 "$2" "$STATE/out" "${@:5}" >"$STATE/log" 2>&1 \
    || { echo "FAIL $1: it must never fail"; cat "$STATE/log"; exit 1; }
  calls="$(tr '\n' ';' <"$STATE/calls")"
  if [ "$(cat "$STATE/output")" != "taken=$3" ] || [ "$calls" != "$4" ]; then
    echo "FAIL $1: $(cat "$STATE/output"), calls '$calls' (expected taken=$3, '$4')"; cat "$STATE/log"; exit 1
  fi
  if [ "$3" = true ]; then [ -d "$STATE/out" ]; else [ ! -e "$STATE/out" ]; fi || { echo "FAIL $1: output directory"; exit 1; }
  echo "ok $1"
}

mkdir "$work/taken"
echo "{\"workflow_runs\":[$(run 7 completed)]}" >"$work/taken/runs.1"
echo "{\"artifacts\":[$(artifact aethyme-t-linux),$(artifact release-helpers)]}" >"$work/taken/artifacts.7"
take taken t-linux true "download 7 aethyme-t-linux;download 7 release-helpers;" release-helpers

# A run still going is waited for, and its archive taken before it ends.
mkdir "$work/waits"
echo "{\"workflow_runs\":[$(run 7 in_progress)]}" >"$work/waits/runs.1"
echo '{"artifacts":[]}' >"$work/waits/artifacts.7"
echo "{\"artifacts\":[$(artifact aethyme-t-linux)]}" >"$work/waits/artifacts.7.3"
take waits t-linux true "download 7 aethyme-t-linux;"

# Without a usable archive the job builds: no run, a missing helper, an expired
# one, an archive of another version, and a refused download.
mkdir "$work/none"; echo '{"workflow_runs":[]}' >"$work/none/runs.1"
take none t-linux false ""
mkdir "$work/partial"; cp "$work/taken/runs.1" "$work/partial/"
echo "{\"artifacts\":[$(artifact aethyme-t-linux)]}" >"$work/partial/artifacts.7"
take partial t-linux false "" release-helpers
mkdir "$work/expired"; cp "$work/taken/runs.1" "$work/expired/"
echo "{\"artifacts\":[$(artifact aethyme-t-linux true)]}" >"$work/expired/artifacts.7"
take expired t-linux false ""
mkdir "$work/version"; cp "$work/taken/runs.1" "$work/taken/artifacts.7" "$work/version/"
FILE=aethyme-v9.9.9-t-linux.tar.gz take version t-linux false "download 7 aethyme-t-linux;"
mkdir "$work/refused"; cp "$work/taken/runs.1" "$work/taken/artifacts.7" "$work/refused/"; touch "$work/refused/refuse"
take refused t-linux false "download 7 aethyme-t-linux;"

# Another commit, event, workflow or repository never counts.
mkdir "$work/foreign"
echo "{\"workflow_runs\":[$(run 1 completed 2222222222222222222222222222222222222222),$(run 2 completed $sha push),$(run 3 completed $sha workflow_dispatch oss-ci.yml),$(run 4 completed $sha workflow_dispatch release.yml x/r)]}" >"$work/foreign/runs.1"
for i in 1 2 3 4; do cp "$work/taken/artifacts.7" "$work/foreign/artifacts.$i"; done
take foreign t-linux false ""

# Unreadable runs end in a build, not in a failure.
mkdir "$work/unreadable"
take unreadable t-linux false ""

mkdir "$work/windows"; cp "$work/taken/runs.1" "$work/windows/"
echo "{\"artifacts\":[$(artifact aethyme-t-windows-msvc)]}" >"$work/windows/artifacts.7"
FILE=aethyme-v1.2.3-t-windows-msvc.zip take windows t-windows-msvc true "download 7 aethyme-t-windows-msvc;"
