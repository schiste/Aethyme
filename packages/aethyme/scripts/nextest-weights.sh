#!/usr/bin/env bash
# Regenerate packages/aethyme/rust/.config/test-weights.tsv from nextest junit
# reports of passing CI runs (the `rust-tests-junit-shard-N` artifacts).
#
#     for n in $(seq 10); do gh run download RUN -n rust-tests-junit-shard-$n -D dl/RUN/$n; done
#     packages/aethyme/scripts/nextest-weights.sh dl/*/*/junit.xml \
#         > packages/aethyme/rust/.config/test-weights.tsv
#
# Output is `binary-id<TAB>test name<TAB>seconds`, the median over the given
# reports, for tests at or above NEXTEST_WEIGHT_MIN seconds (default 1.0).
# Lighter tests are left out and get a small default weight when the shards
# are packed (nextest-shard.sh), so the file stays small and a stale or empty
# file only makes the shards less even; it never changes which tests run.
set -euo pipefail

if [ $# -eq 0 ]; then
    echo "usage: $0 JUNIT.xml..." >&2
    exit 2
fi

LC_ALL=C awk -v min="${NEXTEST_WEIGHT_MIN:-1.0}" '
function attr(s, key,    m) {
    if (match(s, " " key "=\"[^\"]*\"")) {
        m = substr(s, RSTART + length(key) + 3, RLENGTH - length(key) - 4)
        return m
    }
    return ""
}
/<testcase / {
    name = attr($0, "name"); cls = attr($0, "classname"); t = attr($0, "time")
    if (name == "" || cls == "" || t == "") next
    k = cls "\t" name
    n[k]++
    v[k, n[k]] = t + 0
}
END {
    print "# nextest-weights.sh: median seconds per test from " ARGC - 1 " junit files"
    for (k in n) {
        c = n[k]
        for (i = 2; i <= c; i++) {
            x = v[k, i]
            for (j = i - 1; j >= 1 && v[k, j] > x; j--) v[k, j + 1] = v[k, j]
            v[k, j + 1] = x
        }
        m = (c % 2) ? v[k, (c + 1) / 2] : (v[k, c / 2] + v[k, c / 2 + 1]) / 2
        if (m >= min) printf "%s\t%.2f\n", k, m
    }
}' "$@" | { IFS= read -r header; echo "$header"; LC_ALL=C sort; }
