#!/usr/bin/env bash
# Self-test for nextest-shard.sh: every listed test lands in exactly one shard,
# a test without a weight is still assigned, and heavy tests are spread out.
set -euo pipefail
here="$(cd -- "$(dirname -- "$0")" && pwd)"
dir="$(mktemp -d "${TMPDIR:-/tmp}/nextest-shard-test.XXXXXX")"
trap 'rm -rf "$dir"' EXIT

# 40 tests across two binaries; four are heavy, six are new (no weight).
for i in $(seq 1 20); do printf 'crate-a\tmod::t%02d\n' "$i"; done >"$dir/list.tsv"
for i in $(seq 1 14); do printf 'crate-a::it/b\tcase_%02d\n' "$i"; done >>"$dir/list.tsv"
for i in $(seq 1 6); do printf 'crate-a::new\tnew_%02d\n' "$i"; done >>"$dir/list.tsv"
{
    printf '# header\n'
    printf 'crate-a\tmod::t01\t30\ncrate-a\tmod::t02\t30\ncrate-a\tmod::t03\t30\ncrate-a\tmod::t04\t30\n'
    printf 'crate-a\tmod::gone\t99\n'
} >"$dir/weights.tsv"

count=4
total=0
for k in $(seq 1 "$count"); do
    out="$("$here/nextest-shard.sh" --weights "$dir/weights.tsv" --list "$dir/list.tsv" \
        --shard "$k" --count "$count" --config "$dir/shard$k.toml" --assignments "$dir/asg$k.tsv" 2>/dev/null)"
    n="$(sed -n 's/^count=//p' <<<"$out")"
    total=$((total + n))
    grep -q "^default-filter = '''" "$dir/shard$k.toml" || { echo "FAIL: shard $k has no default-filter" >&2; exit 1; }
done
[ "$total" -eq 40 ] || { echo "FAIL: shards cover $total of 40 tests" >&2; exit 1; }
# Each test is assigned to exactly one shard, and the four heavy ones are apart.
cut -f2,3 "$dir/asg1.tsv" | sort | uniq -d | grep -q . && { echo "FAIL: a test is assigned twice" >&2; exit 1; }
[ "$(cut -f2,3 "$dir/asg1.tsv" | sort -u | wc -l | tr -d ' ')" -eq 40 ] || { echo "FAIL: assignment is not the full list" >&2; exit 1; }
heavy="$(grep -E 'mod::t0[1-4]	' "$dir/asg1.tsv" | cut -f1 | sort -u | wc -l | tr -d ' ')"
[ "$heavy" -eq 4 ] || { echo "FAIL: heavy tests share shards ($heavy distinct)" >&2; exit 1; }
# A name outside the quotable character set is refused, not guessed at.
printf 'crate-a\tbad name\n' >"$dir/bad.tsv"
if "$here/nextest-shard.sh" --weights "$dir/weights.tsv" --list "$dir/bad.tsv" --shard 1 --count 2 --config "$dir/bad.toml" 2>/dev/null; then
    echo "FAIL: unquotable name accepted" >&2; exit 1
fi
echo "nextest-shard.sh self-test passed"
