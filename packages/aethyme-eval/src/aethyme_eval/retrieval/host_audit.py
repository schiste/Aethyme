"""Reconcile independent host expectations with local stage observations."""

import argparse
import json
import re
from collections import Counter, defaultdict
from pathlib import Path

IDENT = re.compile(r"[a-zA-Z0-9_-]{1,128}")
SURFACES = {
    "hook.UserPromptSubmit",
    "hook.SessionStart",
    "knowledge",
    "broker",
    "reader",
}
STAGES = {"dispatch", "queue", "service", "delivery", "followup", "terminal"}
OUTCOMES = {
    "ok",
    "partial",
    "silent",
    "stale",
    "refused",
    "failed",
    "cancelled",
    "invalid",
    "timeout",
    "dropped",
    "unavailable",
    "unknown",
}


def parse_rows(lines, expected):
    rows = defaultdict(list)
    malformed = 0
    for line in lines:
        try:
            row = json.loads(line)
            if not isinstance(row, dict):
                raise TypeError
            # The host must allocate a unique trace per invocation for legacy log joins.
            if not expected and "invocation_id" not in row:
                command = row.get("command", "")
                surface = command if command in SURFACES else command.split(".")[0]
                if command == "submit":
                    surface = "broker"
                sample = row.get("knowledge_delivery") or row.get("knowledge_request") or {}
                outcome = sample.get("status", row.get("outcome", "unknown"))
                outcome = {
                    "denied": "refused",
                    "succeeded": "ok",
                    "environment_failure": "failed",
                }.get(outcome, outcome)
                if row.get("hook_delivery") == "silent" and outcome in (
                    "ok",
                    "verify_revision",
                ):
                    outcome = "silent"
                elif (
                    row.get("hook_delivery") == "output_error"
                    or row.get("exit", 0) != 0
                    and outcome in ("ok", "partial", "unknown")
                ):
                    outcome = "failed"
                elif outcome == "verify_revision":
                    outcome = "ok"
                row = {
                    "invocation_id": row.get("knowledge_trace"),
                    "surface": surface,
                    "stage": "terminal",
                    "ts_ms": row.get("ts"),
                    "outcome": outcome,
                }
            if set(row) != {"invocation_id", "surface", "stage", "ts_ms", "outcome"}:
                raise ValueError
            ident, surface, stage, ts, outcome = (
                row[k] for k in ("invocation_id", "surface", "stage", "ts_ms", "outcome")
            )
            if (
                not isinstance(ident, str)
                or not IDENT.fullmatch(ident)
                or surface not in SURFACES
                or stage not in STAGES
                or outcome not in OUTCOMES
                or type(ts) is not int
                or ts < 0
            ):
                raise ValueError
        except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
            malformed += 1
            continue
        rows[(ident, surface, stage)].append((ts, outcome))
    if expected and (malformed or any(len(events) != 1 for events in rows.values())):
        raise ValueError("invalid or duplicate independent host expectations")
    if expected and not rows:
        raise ValueError("independent host expectations are empty")
    return rows, malformed


def reconcile(expected_lines, observed_lines, grace_ms=1000):
    """Count each independently expected stage once; late and wrong results fail coverage."""
    if type(grace_ms) is not int or grace_ms < 0:
        raise ValueError("invalid grace interval")
    expected, _ = parse_rows(expected_lines, True)
    observed, malformed = parse_rows(observed_lines, False)
    groups = defaultdict(Counter)
    totals = Counter(malformed_observed=malformed)
    stage_times = defaultdict(dict)
    for key, [(target, outcome)] in expected.items():
        ident, surface, stage = key
        actual = observed.pop(key, [])
        valid = [(ts, value) for ts, value in actual if target <= ts <= target + grace_ms]
        counts = Counter(
            expected=1,
            observed=int(bool(actual)),
            missing=int(not actual),
            duplicate=max(0, len(actual) - 1),
        )
        counts["late"] = sum(ts > target + grace_ms for ts, _ in actual)
        counts["early"] = sum(ts < target for ts, _ in actual)
        counts["outcome_mismatch"] = sum(value != outcome for _, value in actual)
        counts["covered"] = int(any(value == outcome for _, value in valid))
        counts["unambiguous"] = int(len(actual) == 1 and counts["covered"] == 1)
        if counts["unambiguous"]:
            stage_times[(ident, surface)][stage] = actual[0][0]
        totals.update(counts)
        for group in (
            f"surface:{surface}",
            f"stage:{stage}",
            f"surface-stage:{surface}/{stage}",
            f"outcome:{outcome}",
        ):
            groups[group].update(counts)
    for (_, surface, stage), actual in observed.items():
        counts = Counter(unexpected=len(actual), duplicate=max(0, len(actual) - 1))
        totals.update(counts)
        for group in (
            f"surface:{surface}",
            f"stage:{stage}",
            f"surface-stage:{surface}/{stage}",
        ):
            groups[group].update(counts)
    return {
        "stage_timings_ms": stage_timings(stage_times),
        "schema": "host-reconciliation/v1",
        "grace_ms": grace_ms,
        "totals": {
            **totals,
            "coverage": totals["covered"] / totals["expected"],
            "unambiguous_coverage": totals["unambiguous"] / totals["expected"],
        },
        "groups": {
            group: {
                **counts,
                "coverage": counts["covered"] / counts["expected"] if counts["expected"] else None,
            }
            for group, counts in sorted(groups.items())
        },
    }


def stage_timings(stage_times):
    """Report observed durations for unambiguous endpoints; keep nested intervals separate."""
    phases = (
        ("dispatch", "terminal"),
        ("queue", "service"),
        ("service", "delivery"),
        ("delivery", "followup"),
        ("dispatch", "delivery"),
    )
    report = {}
    for start, end in phases:
        durations = [
            row[end] - row[start] for row in stage_times.values() if start in row and end in row
        ]
        valid = sorted(value for value in durations if value >= 0)
        report[f"{start}-{end}"] = {
            "samples": len(valid),
            "invalid_order": len(durations) - len(valid),
            "mean": sum(valid) / len(valid) if valid else None,
        }
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("expected", type=Path)
    parser.add_argument("observed", type=Path)
    parser.add_argument("--grace-ms", type=int, default=1000)
    args = parser.parse_args()
    with args.expected.open("rb") as host, args.observed.open("rb") as metrics:
        print(json.dumps(reconcile(host, metrics, args.grace_ms), sort_keys=True))


if __name__ == "__main__":
    main()
