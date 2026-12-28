#!/usr/bin/env bash
# Tests check-macos-suite.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/check-macos-suite.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[ "$ANSWER" != error ] || exit 1
jq -r "$4" <<<"{\"workflow_runs\":[$ANSWER]}"
STUB
chmod +x "$work/bin/gh"

# run <id> <conclusion> [branch] [workflow] [repository]
run() {
  printf '{"id":%s,"conclusion":"%s","head_sha":"abc","head_branch":"%s","path":".github/workflows/%s","head_repository":{"full_name":"%s"}}' \
    "$1" "$2" "${3:-main}" "${4:-macos-suite.yml}" "${5:-o/r}"
}
# check <case> <expected exit> <expected words> <answer>
check() {
  local code=0 out
  out="$(ANSWER="$4" PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r POLL_SECONDS=0 MAX_ERRORS=2 bash "$script" 2>&1)" || code=$?
  if [ "$code" != "$2" ] || [[ "$out" != *"$3"* ]]; then
    echo "FAIL $1: exit $code, $out"; exit 1
  fi
  echo "ok $1"
}

check passed 0 "run 5" "$(run 5 success)"
check failed 1 "runs/5" "$(run 5 failure)"
check timed-out 1 "timed_out" "$(run 5 timed_out)"
# The newest verdict counts; a cancelled run is none.
check fixed 0 "run 6" "$(run 5 failure),$(run 6 success)"
check broken-again 1 "runs/6" "$(run 5 success),$(run 6 failure)"
check newer-cancelled 1 "runs/5" "$(run 5 failure),$(run 6 cancelled)"
check never-ran 1 "no verdict" ""
check foreign 1 "no verdict" "$(run 1 success other),$(run 2 success main macos-tests.yml),$(run 3 success main macos-suite.yml fork/r)"
check unreadable 1 "could not read" error
