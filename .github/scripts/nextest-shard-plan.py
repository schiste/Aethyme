#!/usr/bin/env python3
"""Duration-balanced nextest shards, from a committed plan.

``filter I/N`` prints the nextest filterset of shard I. Shards 1..N-1 run the
groups the plan lists for them; shard N runs everything else, so a new or
renamed test runs exactly once without the plan knowing it.

``plan`` rewrites the plan from the shard JUnit reports of one or more runs
(``<dir>/<shard>/junit.xml``, as the ``rust-tests-junit-shard-*`` artifacts
download):

    gh run download <run> -p 'rust-tests-junit-shard-*' -D <dir>
    python3 .github/scripts/nextest-shard-plan.py plan [--shards 5] <dir> [<dir>...]

Five shards are the macOS plan, made from the reports of a macos-tests.yml run.

A group is a top-level test module (``name::``, across binaries) or, for a
test outside any module, its exact name (``=name``).
"""

from __future__ import annotations

import argparse
import collections
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

PLAN = Path(__file__).resolve().parent.parent / "nextest-shard-plan.txt"
# The shard count names the platform: Linux runs ten shards, macOS five, which
# is how many Macs GitHub lends an account at once.
MACOS_PLAN = PLAN.with_name("nextest-shard-plan-macos.txt")
# Module and test names are Rust identifiers; anything else would need
# filterset escaping.
GROUP = re.compile(r"=?[A-Za-z0-9_]+|[A-Za-z0-9_]+::")


def durations(directories: list[Path]) -> dict[str, float]:
    """Mean seconds per run of each group."""
    totals: collections.Counter[str] = collections.Counter()
    for directory in directories:
        reports = sorted(directory.glob("*/junit.xml"))
        if not reports:
            raise SystemExit(f"error: no shard reports under {directory}")
        for report in reports:
            for case in ET.parse(report).getroot().iter("testcase"):
                module, inside, _ = case.get("name", "").partition("::")
                group = module + "::" if inside else "=" + module
                totals[group] += float(case.get("time") or 0.0) / len(directories)
    return dict(totals)


def build_plan(groups: dict[str, float], shards: int, top: int) -> str:
    """Longest first onto the lightest shard. The ``top`` heaviest groups are
    placed; the rest of the time is the last shard's starting load."""
    heaviest = sorted(groups.items(), key=lambda item: (-item[1], item[0]))[:top]
    loads = [0.0] * shards
    loads[-1] = sum(groups.values()) - sum(seconds for _, seconds in heaviest)
    lines = []
    for group, seconds in heaviest:
        shard = loads.index(min(loads))
        loads[shard] += seconds
        if shard != shards - 1:
            lines.append(f"{shard + 1} {group}")
    head = [
        "# Written by .github/scripts/nextest-shard-plan.py plan; do not edit.",
        f"shards {shards}",
    ]
    return "\n".join(head + sorted(lines, key=lambda l: (int(l.split()[0]), l))) + "\n"


def filterset(plan: str, spec: str) -> str:
    """The filterset of shard ``I/N``."""
    lines = [l.split() for l in plan.splitlines() if l and not l.startswith("#")]
    shards = int(lines[0][1])
    index, _, count = spec.partition("/")
    if int(count) != shards or not 1 <= int(index) <= shards:
        raise SystemExit(f"error: shard {spec} does not fit a plan of {shards} shards")
    owned: list[list[str]] = [[] for _ in range(shards - 1)]
    seen = set()
    for shard, group in lines[1:]:
        if group in seen or not GROUP.fullmatch(group) or not 1 <= int(shard) < shards:
            raise SystemExit(f"error: bad plan line: {shard} {group}")
        seen.add(group)
        owned[int(shard) - 1].append(group)
    terms = []
    for groups in owned:
        modules = [g[:-2] for g in groups if g.endswith("::")]
        parts = [f"test(/^({'|'.join(modules)})::/)"] if modules else []
        parts += [f"test(={g.lstrip('=')})" for g in groups if not g.endswith("::")]
        if not parts:
            raise SystemExit("error: the plan leaves a shard empty")
        terms.append(" | ".join(parts))
    if int(index) == shards:
        return f"not ({' | '.join(terms)})"
    return terms[int(index) - 1]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--plan-file", type=Path, help="default: the plan of that shard count")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("filter").add_argument("shard", help="I/N")
    plan = commands.add_parser("plan")
    plan.add_argument("runs", type=Path, nargs="+")
    plan.add_argument("--shards", type=int, default=10)
    plan.add_argument("--top", type=int, default=200)
    args = parser.parse_args(argv)
    count = args.shard.partition("/")[2] if args.command == "filter" else str(args.shards)
    plan_file = args.plan_file or (MACOS_PLAN if count == "5" else PLAN)
    if args.command == "filter":
        print(filterset(plan_file.read_text(), args.shard))
    else:
        plan_file.write_text(build_plan(durations(args.runs), args.shards, args.top))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
