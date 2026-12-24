#!/usr/bin/env bash
# Tests rerun-unstarted-jobs.sh against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/rerun-unstarted-jobs.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
if [ "$2" = -X ]; then
  echo "$4" >>"$STATE/reruns"
  exit 0
fi
touch "$STATE/reruns"
n=$(($(wc -l <"$STATE/reruns") + 1))
case "$2" in
  */jobs\?*) file="$STATE/jobs.$n" ;;
  *) file="$STATE/run.$n" ;;
esac
jq -r "$4" "$file"
STUB
chmod +x "$work/bin/gh"

run_case() {
  export STATE="$work/$1"
  PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r POLL_SECONDS=0 MAX_RERUNS=2 bash "$script" 7
}
run_json() { printf '{"status":"completed","conclusion":"%s","run_attempt":%s}' "$1" "$2"; }
job() { printf '{"id":%s,"conclusion":"%s","runner_id":%s,"steps":%s}' "$@"; }
reruns() { [ -f "$work/$1/reruns" ] && tr '\n' ' ' <"$work/$1/reruns" || true; }
check() { [ "$2" = "$3" ] || { echo "FAIL $1: expected '$3', got '$2'"; exit 1; }; echo "ok $1"; }

# Two jobs without a runner are rerun one after the other, by their new ids.
# The second attempt has the shape GitHub returned on 2026-12-24.
mkdir "$work/two"
run_json failure 1 >"$work/two/run.1"
run_json cancelled 2 >"$work/two/run.2"
run_json success 3 >"$work/two/run.3"
echo "{\"jobs\":[$(job 1 success 5 '[1]'),$(job 2 cancelled 0 '[]'),$(job 3 cancelled 0 '[]')]}" >"$work/two/jobs.1"
echo "{\"jobs\":[$(job 12 success 6 '[1]'),$(job 13 cancelled null '[]')]}" >"$work/two/jobs.2"
run_case two >/dev/null
check "each job without a runner is rerun" "$(reruns two)" "repos/o/r/actions/jobs/2/rerun repos/o/r/actions/jobs/13/rerun "

# A job that failed or was cancelled on a runner is not retried.
mkdir "$work/real"
run_json failure 1 >"$work/real/run.1"
echo "{\"jobs\":[$(job 2 failure 5 '[1]'),$(job 3 cancelled 5 '[1]')]}" >"$work/real/jobs.1"
run_case real >/dev/null
check "a real failure is left alone" "$(reruns real)" ""

# A run cancelled as a whole is left alone.
mkdir "$work/superseded"
run_json cancelled 1 >"$work/superseded/run.1"
echo "{\"jobs\":[$(job 2 cancelled 0 '[]')]}" >"$work/superseded/jobs.1"
run_case superseded >/dev/null
check "a cancelled run is left alone" "$(reruns superseded)" ""

# A run cancelled while its rerun was running is left alone.
mkdir "$work/stopped"
run_json failure 1 >"$work/stopped/run.1"
run_json cancelled 2 >"$work/stopped/run.2"
echo "{\"jobs\":[$(job 2 cancelled 0 '[]'),$(job 3 cancelled 0 '[]')]}" >"$work/stopped/jobs.1"
echo "{\"jobs\":[$(job 12 cancelled 9 '[1]'),$(job 13 cancelled null '[]')]}" >"$work/stopped/jobs.2"
run_case stopped >/dev/null
check "a run cancelled during a rerun is left alone" "$(reruns stopped)" "repos/o/r/actions/jobs/2/rerun "

# The reruns are bounded.
mkdir "$work/limit"
for n in 1 2 3; do
  run_json failure "$n" >"$work/limit/run.$n"
  echo "{\"jobs\":[$(job "$n" cancelled 0 '[]')]}" >"$work/limit/jobs.$n"
done
run_case limit >"$work/limit/out"
check "the reruns are bounded" "$(wc -l <"$work/limit/reruns" | tr -d ' ')" "2"
grep -q '::warning::' "$work/limit/out" || { echo "FAIL: no warning at the limit"; exit 1; }

# A run that cannot be read ends with an error instead of looping.
mkdir "$work/unreadable"
if run_case unreadable >/dev/null 2>&1; then
  echo "FAIL: an unreadable run was reported as handled"; exit 1
fi
echo "ok an unreadable run ends"

if PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r bash "$script" '7/x' >/dev/null; then
  echo "FAIL: a run id that is not a number was accepted"; exit 1
fi
echo "all passed"
