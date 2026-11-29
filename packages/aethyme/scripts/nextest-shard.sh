#!/usr/bin/env bash
# Pack the tests of a nextest archive into N shards of near-equal measured
# duration and write the nextest tool config that selects shard K.
#
#     nextest-shard.sh --weights FILE --list FILE --shard K --count N --config OUT [--assignments FILE]
#
# FILE for --list holds one `binary-id<TAB>test name` per line: every test in
# the archive. The weights file is `binary-id<TAB>test name<TAB>seconds`
# (nextest-weights.sh); a test with no weight, such as a new one, counts as
# NEXTEST_DEFAULT_WEIGHT seconds (default 0.02) and is packed like any other.
#
# Longest-first greedy packing into the least-loaded shard is deterministic
# over (list, weights), so every shard job derives the same split from the
# same archive and each listed test lands in exactly one shard: a test absent
# from the weights file is balanced, never dropped.
#
# stdout: `count=<tests in shard K>` and `load=<predicted seconds>`; the
# caller compares count with the tests the run executed.
set -euo pipefail

weights="" list="" shard="" count="" config="" assignments=""
while [ $# -gt 0 ]; do
    case "$1" in
        --weights) weights="${2:?}"; shift 2 ;;
        --list) list="${2:?}"; shift 2 ;;
        --shard) shard="${2:?}"; shift 2 ;;
        --count) count="${2:?}"; shift 2 ;;
        --config) config="${2:?}"; shift 2 ;;
        --assignments) assignments="${2:?}"; shift 2 ;;
        *) echo "error: unknown option $1" >&2; exit 2 ;;
    esac
done
for v in weights list shard count config; do
    [ -n "${!v}" ] || { echo "error: --$v is required" >&2; exit 2; }
done
[[ "$shard" =~ ^[0-9]+$ && "$count" =~ ^[0-9]+$ && "$shard" -ge 1 && "$shard" -le "$count" ]] || {
    echo "error: --shard must be within 1..--count" >&2; exit 2; }
[ -s "$list" ] || { echo "error: test list $list is empty" >&2; exit 1; }

# Rust test paths and binary ids use only these characters; anything else
# could not be quoted safely into a filterset, so refuse rather than guess.
if grep -q -v -E '^[A-Za-z0-9_:/.-]+	[A-Za-z0-9_:]+$' "$list"; then
    echo "error: $list holds a binary id or test name outside [A-Za-z0-9_:/.-]" >&2
    exit 1
fi

LC_ALL=C awk -F '\t' -v dflt="${NEXTEST_DEFAULT_WEIGHT:-0.02}" '
FNR == NR { if ($0 !~ /^#/ && NF >= 3) w[$1 "\t" $2] = $3; next }
{ k = $1 "\t" $2; printf "%s\t%s\t%.4f\n", $1, $2, (k in w) ? w[k] : dflt }
' "$weights" "$list" \
    | LC_ALL=C sort -t $'\t' -k3,3gr -k1,1 -k2,2 \
    | LC_ALL=C awk -F '\t' -v n="$count" -v want="$shard" -v config="$config" -v assign="$assignments" '
{
    best = 1
    for (s = 2; s <= n; s++) if (load[s] < load[best]) best = s
    load[best] += $3
    if (assign != "") print best "\t" $1 "\t" $2 "\t" $3 > assign
    if (best == want) { cnt++; names[$1] = names[$1] (names[$1] == "" ? "" : "|") $2 }
}
END {
    expr = ""
    for (b in names)
        expr = expr (expr == "" ? "" : " | ") "(binary_id(=" b ") & test(/^(?:" names[b] ")$/))"
    if (expr == "") expr = "none()"
    printf "[profile.ci]\ndefault-filter = '"'''"'%s'"'''"'\n", expr > config
    close(config)
    printf "count=%d\nload=%.1f\n", cnt, load[want]
    max = 0; min = load[1]
    for (s = 1; s <= n; s++) { if (load[s] > max) max = load[s]; if (load[s] < min) min = load[s] }
    printf "predicted shard load: min %.1fs max %.1fs\n", min, max > "/dev/stderr"
}'
