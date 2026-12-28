#!/usr/bin/env bash
# Coverage regression for nextest-shard-plan.py: whatever the plan lists, every
# test lands in exactly one shard, including tests the plan has never seen.
set -euo pipefail

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/nextest-shard-plan.XXXXXX")
trap 'rm -rf "$work"' EXIT

PYTHONDONTWRITEBYTECODE=1 python3 - "$script_dir" "$work" <<'PY'
import importlib.util, re, sys
from pathlib import Path

scripts, work = Path(sys.argv[1]), Path(sys.argv[2])
spec = importlib.util.spec_from_file_location("plan", scripts / "nextest-shard-plan.py")
plan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(plan)


def matches(expr, name):
    """The filterset subset the planner prints: test(/re/), test(=x), |, not."""
    negated = expr.startswith("not (")
    body = expr[5:-1] if negated else expr
    term = r"test\((?:/\^\([\w|]+\)::/|=\w+)\)"
    assert re.fullmatch(rf"{term}(?: \| {term})*", body), expr
    hit = any(re.search(m, name) for m in re.findall(r"test\(/(.*?)/\)", body))
    hit = hit or name in re.findall(r"test\(=(\w+)\)", body)
    return hit != negated


def check(text, shards, names):
    exprs = [plan.filterset(text, f"{i}/{shards}") for i in range(1, shards + 1)]
    owners = {n: [i for i, e in enumerate(exprs, 1) if matches(e, n)] for n in names}
    bad = {n: o for n, o in owners.items() if len(o) != 1}
    assert not bad, f"not exactly once: {bad}"
    return {n: o[0] for n, o in owners.items()}


report = work / "run" / "shard-1"
report.mkdir(parents=True)
seconds = {"slow::a": 90, "slow::b": 1, "mid::tests::a": 50, "root_slow": 40, "tail::a": 5}
cases = "".join(f'<testcase name="{n}" classname="c" time="{s}"/>' for n, s in seconds.items())
(report / "junit.xml").write_text(f"<testsuites><testsuite>{cases}</testsuite></testsuites>")
text = plan.build_plan(plan.durations([work / "run"]), 3, 3)
owners = check(text, 3, [*seconds, "brand_new", "new::module", "slow::added", "slow_x::a", "xslow::a", "root_slower"])
assert owners["slow::added"] == owners["slow::a"], "a module stays together"
assert owners["brand_new"] == owners["new::module"] == owners["slow_x::a"] == 3, "unknown tests go last"

for plan_file, shards in ((plan.MACOS_PLAN, 5), (plan.PLAN, 10)):
    committed = plan_file.read_text()
    listed = [line.split()[1] for line in committed.splitlines()[2:]]
    names = [g[:-2] + "::t" if g.endswith("::") else g.lstrip("=") for g in listed]
    check(committed, shards, names + ["brand_new", "new::module"])

for bad in ("1/12", "0/10", "11/10"):
    try:
        plan.filterset(committed, bad)
    except SystemExit:
        continue
    raise AssertionError(f"accepted shard {bad}")
print(f"ok: {len(listed)} listed groups, every test in exactly one shard")
PY
