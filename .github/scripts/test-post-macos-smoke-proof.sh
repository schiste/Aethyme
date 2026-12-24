#!/usr/bin/env bash
# Tests post-macos-smoke-proof.sh and release-tag-commit.sh against a stub `gh`.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/post-macos-smoke-proof.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
# v1.0.0 is annotated, v1.0.1 names its commit directly, v1.0.2 names a tree.
cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
sha() { printf "%040d" 0 | tr 0 "$1"; }
case "$*" in
  "api repos/o/r/git/ref/tags/v1.0.0") echo "{\"object\":{\"type\":\"tag\",\"sha\":\"$(sha 3)\"}}" ;;
  "api repos/o/r/git/tags/$(sha 3)") echo "{\"object\":{\"type\":\"commit\",\"sha\":\"$(sha 1)\"}}" ;;
  "api repos/o/r/git/ref/tags/v1.0.1") echo "{\"object\":{\"type\":\"commit\",\"sha\":\"$(sha 2)\"}}" ;;
  "api repos/o/r/git/ref/tags/v1.0.2") echo "{\"object\":{\"type\":\"tree\",\"sha\":\"$(sha 4)\"}}" ;;
  "api -X POST "*) echo "$*" >>"$POSTS" ;;
  *) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
esac
STUB
chmod +x "$work/bin/gh"
digest=$(printf '%064d' 7)

# expect <case> <the one post, or nothing> <version> <digest> <result>
expect() {
  local rc=0 want=0
  : >"$work/posts"
  [ -n "$2" ] || want=1
  POSTS="$work/posts" PATH="$work/bin:$PATH" GITHUB_REPOSITORY=o/r GH_RETRY_ATTEMPTS=1 \
    bash "$script" "$3" "$4" "$5" >"$work/out" 2>&1 || rc=$?
  if [ "$rc" != "$want" ] || [ "$(cat "$work/posts")" != "$2" ]; then
    echo "FAIL $1: exit $rc"; cat "$work/out" "$work/posts"; exit 1
  fi
  echo "ok $1"
}
one=1111111111111111111111111111111111111111
two=2222222222222222222222222222222222222222
fields="-f context=release/macos-smoke -f description=sha256:$digest"
expect "an annotated tag" "api -X POST repos/o/r/statuses/$one -f state=success $fields passed on Apple Silicon (v1.0.0) --silent" 1.0.0 "$digest" success
expect "a plain tag" "api -X POST repos/o/r/statuses/$two -f state=success $fields passed on Apple Silicon (v1.0.1) --silent" 1.0.1 "$digest" success
expect "a failure" "api -X POST repos/o/r/statuses/$one -f state=failure $fields FAILED on Apple Silicon (v1.0.0) --silent" 1.0.0 "$digest" failure
expect "a missing tag" "" 9.9.9 "$digest" success
expect "a tag that names no commit" "" 1.0.2 "$digest" success
# shellcheck disable=SC2016 # the text must reach the script as it is
for version in "" v1.0.0 1.0 1.0.0-rc.1 1.0.0/../x '1.0.0;id' '$(id)' $'1.0.0\n1.0.0'; do
  expect "version '$version'" "" "$version" "$digest" success
  grep -q "must be" "$work/out" || { echo "FAIL: the version reached GitHub"; exit 1; }
done
for bad in "" "${digest%?}" "${digest}0" "${digest%?}A" "$digest $digest"; do
  expect "digest '$bad'" "" 1.0.0 "$bad" success
done
for bad in "" pending error "success -f context=x"; do
  expect "result '$bad'" "" 1.0.0 "$digest" "$bad"
done
echo "all passed"
