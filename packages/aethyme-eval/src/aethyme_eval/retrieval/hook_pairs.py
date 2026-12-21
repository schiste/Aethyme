"""Audit alternating hook trials. Never print raw command metrics or session identifiers."""

import argparse
import json
import math
import statistics
from collections import defaultdict
from pathlib import Path

FIELDS = ("wall", "cpu", "duration", "broker", "graph", "rss")
PHASES = ("changed", "repeat")
ARMS = ("old", "new")


def _valid(row):
    if any(
        type(row.get(k)) not in (int, float) or not math.isfinite(row[k]) or row[k] < 0
        for k in FIELDS
    ):
        return False
    p = row.get("profiling")
    if not isinstance(p, dict) or type(p.get("expected")) is not int or p["expected"] <= 0:
        return False
    if p.get("observed") != p["expected"] or p.get("open") != 0 or p.get("terminal") != "success":
        return False
    if type(row.get("output")) is not int or type(row.get("included")) is not int:
        return False
    if row["phase"] == "repeat":
        return (
            row.get("mode") == "unchanged"
            and row["included"] == 0
            and row.get("delivery") == "silent"
            and row["output"] == 0
        )
    return (
        row.get("mode") in ("replace", "append")
        and row["included"] > 0
        and row.get("delivery") == "context"
        and row["output"] > 0
    )


def _summary(values):
    if not values:
        return {"median": None, "p95": None}
    return {
        "median": statistics.median(values),
        "p95": sorted(values)[math.ceil(len(values) * 0.95) - 1] if len(values) >= 30 else None,
    }


def audit(rows, expected):
    if type(expected) is not int or expected < 1:
        raise ValueError("positive pair count required")
    pairs = defaultdict(list)
    for row in rows:
        key = row["pair"]
        if type(key) is not int or not 0 <= key < expected:
            raise ValueError("out-of-range pair")
        pairs[key].append(row)
    samples = defaultdict(list)
    complete = 0
    for group in pairs.values():
        keys = {(r["phase"], r["arm"]) for r in group}
        if len(group) != 4 or keys != {(p, a) for p in PHASES for a in ARMS}:
            continue
        if not all(map(_valid, group)):
            continue
        complete += 1
        for row in group:
            samples[row["phase"], row["arm"]].append(row)
    metrics = {}
    for phase in PHASES:
        metrics[phase] = {}
        for arm in ARMS:
            records = samples[phase, arm]
            metrics[phase][arm] = {k: _summary([r[k] for r in records]) for k in FIELDS}
        metrics[phase]["paired_wall_delta"] = _summary(
            [
                b["wall"] - a["wall"]
                for a, b in zip(samples[phase, "old"], samples[phase, "new"], strict=True)
            ]
        )
    return {
        "schema_version": "hook-pairs-v1",
        "expected": expected,
        "complete": complete,
        "excluded": expected - complete,
        "metrics": metrics,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--expected", type=int, required=True)
    args = parser.parse_args()
    with args.input.open() as stream:
        result = audit(map(json.loads, stream), args.expected)
    print(json.dumps(result, sort_keys=True, allow_nan=False))
    if result["excluded"]:
        raise SystemExit(3)


if __name__ == "__main__":
    main()
