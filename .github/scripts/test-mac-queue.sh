#!/usr/bin/env bash
# Tests mac-queue.py against a stub `gh` with recorded answers.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/mac-queue.py"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# The answer to a path is the file named after it; no file is a failed request.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
file="$STATE/$(tr '/?=&' '____' <<<"$2")"
[ -f "$file" ] || { echo "HTTP 502" >&2; exit 1; }
cat "$file"
STUB
chmod +x "$work/bin/gh"

ago() { python3 -c "
import datetime as d
print((d.datetime.now(d.timezone.utc)-d.timedelta(seconds=$1)).strftime('%Y-%m-%dT%H:%M:%SZ'))"; }
# job <status> <conclusion> <age in seconds> [label]
job() { printf '{"status":"%s","conclusion":%s,"created_at":"%s","labels":["%s"]}' "$1" "$2" "$(ago "$3")" "${4:-macos-26-intel}"; }
jobs() { local IFS=,; echo "{\"jobs\":[$*]}"; }
put() { mkdir -p "$work/$1"; cat >"$work/$1/$(tr '/?=&' '____' <<<"$2")"; }
own() { put "$1" "repos/o/r/actions/runs/7/jobs?filter=latest&per_page=100"; }
# The account has o/r and o/other; o/other has the runs given.
account() {
  echo '[{"full_name":"o/r","owner":{"login":"o"}},{"full_name":"o/other","owner":{"login":"o"}},{"full_name":"org/x","owner":{"login":"org"}}]' \
    | put "$1" "user/repos?affiliation=owner&sort=pushed&per_page=30"
  echo '{"head_sha":"ours"}' | put "$1" "repos/o/r/actions/runs/7"
  for s in in_progress queued; do
    echo '{"workflow_runs":[{"id":7,"head_sha":"ours"}]}' | put "$1" "repos/o/r/actions/runs?status=$s&per_page=30"
    echo '{"workflow_runs":[]}' | put "$1" "repos/o/other/actions/runs?status=$s&per_page=30"
  done
}
other() {
  echo "{\"workflow_runs\":[{\"id\":9,\"head_sha\":\"${2:-theirs}\"}]}" | put "$1" "repos/o/other/actions/runs?status=queued&per_page=30"
  put "$1" "repos/o/other/actions/runs/9/jobs?filter=latest&per_page=100"
}
expect() {
  local got code=0
  got=$(STATE="$work/$1" PATH="$work/bin:$PATH" python3 "$script" o/r 7 2>"$work/$1/err") || code=$?
  [[ "$code" = "$2" && "$got" == $3 ]] || { echo "FAIL $1: exit $code, '$got' (expected $2, '$3')"; cat "$work/$1/err"; exit 1; }
  echo "ok $1"
}

jobs "$(job queued null 60)" "$(job queued null 9000 ubuntu-latest)" | own fresh
expect fresh 0 "ok *"

jobs "$(job queued null 900)" "$(job queued null 60)" | own lost; account lost
expect lost 0 "restart 1 Mac job(s) without a machine for up to 15 min*"

# The state of 2026-12-29: another repository queued first.
jobs "$(job queued null 900)" | own backlog; account backlog
jobs "$(job queued null 9000 macos-15)" "$(job in_progress null 9000 macos-15)" "$(job queued null 9000 ubuntu-latest)" | other backlog
expect backlog 0 "backlog *at least 1 queued before them and 1 running (o/other 2)"

# Jobs that queued later do not hold ours up; five running ones do.
jobs "$(job queued null 900)" | own later; account later
jobs "$(job queued null 400 macos-15)" | other later
expect later 0 "restart *"
r="$(job in_progress null 100 macos-15)"
jobs "$(job queued null 900)" | own full; account full
jobs "$r" "$r" "$r" "$r" "$r" | other full
expect full 0 "backlog *5 running*"

# The same release's own build, queued for another kind of Mac, is not ahead.
jobs "$(job queued null 900)" | own sibling; account sibling
jobs "$(job queued null 2000 macos-15)" | other sibling ours
expect sibling 0 "restart *"

jobs "$(job queued null 900)" "$(job in_progress null 900)" | own partly
expect partly 0 "wait *"
jobs "$(job queued null 900)" "$(job completed '"success"' 900)" | own passed
expect passed 0 "wait *"

# An unreadable repository is named; an unreadable run is an error.
jobs "$(job queued null 900)" | own unread; account unread
rm "$work/unread/$(tr '/?=&' '____' <<<"repos/o/other/actions/runs?status=queued&per_page=30")"
expect unread 0 "restart *could not read o/other"
mkdir "$work/broken"
expect broken 1 ""
