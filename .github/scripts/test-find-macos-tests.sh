#!/usr/bin/env bash
# Tests find-macos-tests.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/find-macos-tests.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# Read n gets answers.<n>, or else the last one there is; `error` fails the read.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
echo x >>"$STATE/reads"; n=$(($(wc -l <"$STATE/reads")))
while [ ! -f "$STATE/answers.$n" ]; do n=$((n - 1)); done
[ "$(cat "$STATE/answers.$n")" != error ] || exit 1
jq -r "$4" "$STATE/answers.$n"
STUB
chmod +x "$work/bin/gh"

sha=1111111111111111111111111111111111111111
# run <id> <status> <conclusion or null> [sha] [workflow] [repository] [event]
run() {
  local c="\"$3\""; [ "$3" != null ] || c=null
  printf '{"id":%s,"status":"%s","conclusion":%s,"head_sha":"%s","path":".github/workflows/%s","head_repository":{"full_name":"%s"},"event":"%s"}' \
    "$1" "$2" "$c" "${4:-$sha}" "${5:-macos-tests.yml}" "${6:-o/r}" "${7:-workflow_dispatch}"
}
# find <case> <expected answer> <expected reads> <answer>...; an answer is
# `error` or a comma-separated list of runs.
find_run() {
  export STATE="$work/$1"
  local name="$1" want="$2" reads="$3" n=0 got answer
  shift 3; mkdir "$STATE"
  for answer in "$@"; do
    n=$((n + 1))
    if [ "$answer" = error ]; then echo error; else echo "{\"workflow_runs\":[$answer]}"; fi >"$STATE/answers.$n"
  done
  got="$(PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_SHA=$sha POLL_SECONDS=0 MAX_ERRORS=3 bash "$script" 2>"$STATE/log")"
  n=$(($(wc -l <"$STATE/reads")))
  if [ "$got" != "run=$want" ] || [ "$n" != "$reads" ]; then
    echo "FAIL $name: '$got' after $n reads (expected 'run=$want' after $reads)"; cat "$STATE/log"; exit 1
  fi
  echo "ok $name"
}

find_run none "" 1 ""
find_run passed 5 1 "$(run 5 completed success)"
find_run failed "" 1 "$(run 5 completed failure)"
find_run timed-out "" 1 "$(run 5 completed timed_out)"
find_run waits-then-passed 5 3 "$(run 5 queued null)" "$(run 5 in_progress null)" "$(run 5 completed success)"
find_run waits-then-failed "" 2 "$(run 5 in_progress null)" "$(run 5 completed failure)"
# The newest verdict counts, whichever it is; a cancelled run is none.
find_run newer-failure "" 1 "$(run 5 completed success),$(run 6 completed failure)"
find_run newer-success 6 1 "$(run 5 completed failure),$(run 6 completed success)"
find_run newer-cancelled 5 1 "$(run 5 completed success),$(run 6 completed cancelled)"
find_run waits-then-cancelled "" 2 "$(run 5 in_progress null)" "$(run 5 completed cancelled)"
# Another commit, workflow, repository or event proves nothing here.
find_run foreign "" 1 "$(run 1 completed success 2222222222222222222222222222222222222222),$(run 2 completed success $sha other.yml),$(run 3 completed success $sha macos-tests.yml fork/r),$(run 4 completed success $sha macos-tests.yml o/r push)"
# Unreadable runs never count as passed; one failed read is retried.
find_run unreadable "" 3 error
find_run read-again 5 2 error "$(run 5 completed success)"
