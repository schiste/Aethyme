"""Offline paired utility evaluation of pinned evidence-delivery experiments.

Inputs are a frozen JSON task list and a JSON object of five arm runs. Each
task specifies id, seed, revision, budget (tokens), verifier, historical and
negative flags, and optionally an independent_group identifier. Each arm run
contains sha256 (of the exact frozen file) and results keyed by task id. A
result repeats the four pins and has verdict (passed, failed, or unknown),
with optional tokens and latency_ms. Missing observations remain unknown.
"""

import argparse
import hashlib
import json
from collections import Counter
from math import isfinite

from . import ratio
from .evidence_cost import TARIFF, check_usage, check_vector, paired_cost
from .paired import interval

ARMS = ("off", "links", "brief", "graph", "history")
PINS = ("seed", "revision", "budget", "verifier")
VERDICTS = ("passed", "failed", "unknown")


def validate(frozen, runs):
    tasks = json.loads(frozen)
    if not isinstance(tasks, list) or not tasks:
        raise ValueError("empty or invalid freeze")
    ids = set()
    for task in tasks:
        if (
            not isinstance(task, dict)
            or not all(
                isinstance(task.get(key), str) and task[key]
                for key in ("id", "revision", "verifier")
            )
            or task["id"] in ids
            or type(task.get("seed")) is not int
            or type(task.get("budget")) is not int
            or task["budget"] <= 0
            or any(type(task.get(flag)) is not bool for flag in ("historical", "negative"))
            or (
                task.get("independent_group") is not None
                and (
                    not isinstance(task["independent_group"], str) or not task["independent_group"]
                )
            )
        ):
            raise ValueError("invalid or duplicate task")
        if TARIFF in task:
            check_vector(task[TARIFF])
        if task.get(TARIFF) != tasks[0].get(TARIFF):
            raise ValueError("all tasks must share frozen prices")
        ids.add(task["id"])
    digest = hashlib.sha256(frozen).hexdigest()
    if not isinstance(runs, dict) or set(runs) != set(ARMS):
        raise ValueError("exactly five arms required")
    for run in runs.values():
        if (
            not isinstance(run, dict)
            or run.get("sha256") != digest
            or not isinstance(run.get("results"), dict)
            or not set(run["results"]) <= ids
        ):
            raise ValueError("freeze mismatch or unexpected result")
        for task in tasks:
            if task["id"] not in run["results"]:
                continue
            result = run["results"][task["id"]]
            if (
                not isinstance(result, dict)
                or any(
                    type(result.get(key)) is not type(task[key]) or result[key] != task[key]
                    for key in PINS
                )
                or result.get("verdict") not in VERDICTS
            ):
                raise ValueError("invalid observation or pin mismatch")
            tokens, latency = result.get("tokens"), result.get("latency_ms")
            if (tokens is not None and (type(tokens) is not int or tokens < 0)) or (
                latency is not None
                and (type(latency) not in (int, float) or not isfinite(latency) or latency < 0)
            ):
                raise ValueError("invalid measurement")
            check_usage(result)
    return tasks


def summarize(tasks, off, candidate):
    transitions = Counter()
    groups, deltas, token_rows, latency_rows = [], [], [], []
    observed = [0, 0]
    for task in tasks:
        rows = [run.get(task["id"]) for run in (off, candidate)]
        for index, row in enumerate(rows):
            observed[index] += int(row is not None)
        before, after = [row or {"verdict": "unknown"} for row in rows]
        first, second = before["verdict"], after["verdict"]
        transitions[first, second] += 1
        if "unknown" not in (first, second):
            deltas.append(int(second == "passed") - int(first == "passed"))
            groups.append(task.get("independent_group"))
            if all(row.get("tokens") is not None for row in (before, after)):
                token_rows.append((before, after))
        if all(row.get("latency_ms") is not None for row in (before, after)):
            latency_rows.append((before, after))
    known = len(deltas)
    independent = None not in groups and len(set(groups)) == known
    costs = []
    latencies = []
    for index in range(2):
        costs.append(
            ratio(
                sum(row[index]["tokens"] for row in token_rows),
                sum(row[index]["verdict"] == "passed" for row in token_rows),
            )
        )
        latencies.append(
            ratio(
                sum(row[index]["latency_ms"] for row in latency_rows),
                len(latency_rows),
            )
        )
    return {
        "tasks": len(tasks),
        "observed": dict(zip(("off", "candidate"), observed, strict=True)),
        "known_pairs": known,
        "unknown_pairs": len(tasks) - known,
        "coverage": ratio(known, len(tasks)),
        "transitions": {
            f"{first}_to_{second}": transitions[first, second]
            for first in VERDICTS
            for second in VERDICTS
        },
        "success_rate": {
            "off": ratio(transitions["passed", "passed"] + transitions["passed", "failed"], known),
            "candidate": ratio(
                transitions["passed", "passed"] + transitions["failed", "passed"], known
            ),
            "delta": ratio(sum(deltas), known),
            "ci95": interval(deltas) if independent else None,
            "declared_distinct_groups": len(set(groups) - {None}),
        },
        "paired_usage": paired_cost(tasks, token_rows),
        "tokens_per_verified_success": {
            "known_pairs": len(token_rows),
            "off": costs[0],
            "candidate": costs[1],
        },
        "mean_latency_ms": {
            "known_pairs": len(latency_rows),
            "off": latencies[0],
            "candidate": latencies[1],
            "delta": latencies[1] - latencies[0] if latency_rows else None,
        },
    }


def compare(frozen, runs):
    tasks = validate(frozen, runs)
    slices = {
        "all": tasks,
        "historical": [task for task in tasks if task["historical"]],
        "negative": [task for task in tasks if task["negative"]],
    }
    off = runs["off"]["results"]
    return {
        "schema": "aethyme-evidence-trials/v1",
        "comparisons": {
            arm: {
                label: summarize(subset, off, runs[arm]["results"])
                for label, subset in slices.items()
            }
            for arm in ARMS
            if arm != "off"
        },
        "interpretation": (
            "Success rates and costs use comparable pairs only. Confidence intervals are "
            "exploratory, require at least 30 known pairs with distinct declared independent "
            "groups, and do not establish promotion eligibility."
        ),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frozen", type=argparse.FileType("rb"))
    parser.add_argument("trials", type=argparse.FileType("r"))
    args = parser.parse_args()
    try:
        report = compare(args.frozen.read(), json.load(args.trials))
    except (ValueError, RecursionError, OverflowError):
        # Never echo untrusted input or parse exception details.
        parser.error("invalid evidence trial input")
    print(json.dumps(report, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
