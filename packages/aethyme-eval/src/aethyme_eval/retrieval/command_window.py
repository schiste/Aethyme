"""Aggregate one fixed interval of a local command log, without exporting payloads."""

import argparse
import json
from collections import Counter, defaultdict
from math import ceil
from pathlib import Path
from statistics import median

from .host_audit import parse_rows, reconcile

PHASES = (
    "broker_open",
    "broker_open_database",
    "store_verified_open",
    "store_identity_capture",
    "knowledge_hook_delta",
    "subprocess_git",
)
COMMANDS = (
    "hook.UserPromptSubmit",
    "hook.SessionStart",
    "knowledge.brief",
    "knowledge.request",
    "knowledge.mcp",
    "knowledge.read",
    "submit",
    "sync",
    "push",
    "commit",
    "resources.run",
)


def summarize(values):
    xs = sorted(values)
    return {"n": len(xs), "median": median(xs), "p95": xs[ceil(0.95 * len(xs)) - 1]}


def measure(row, counts, samples):
    counts["events"] += 1
    code = row.get("exit")
    counts["unknown_exit"] += type(code) is not int
    counts["nonzero_exit"] += type(code) is int and code != 0
    if type(code) is int and code != 0:
        # Keep identifiers, error text and unrecognized reasons out of shared summaries.
        reason = row.get("outcome_reason")
        if reason in (
            "gate_failed",
            "session_push_refused",
            "failed_unclassified",
            "refused_unclassified",
        ):
            counts["reason_" + reason] += 1
        else:
            counts["reason_other"] += 1
    request = row.get("knowledge_request")
    if isinstance(request, dict):
        status = request.get("status")
        if status in ("partial", "stale", "denied", "invalid", "cancelled", "ok"):
            counts["request_" + status] += 1
        else:
            counts["request_other"] += 1
    trace = row.get("knowledge_trace")
    counts["traced"] += isinstance(trace, str) and bool(trace)
    cov = row.get("knowledge_coverage")
    if isinstance(cov, dict):
        counts["coverage_rows"] += 1
        if all(type(cov.get(k)) is int and cov[k] >= 0 for k in ("expected", "observed", "open")):
            counts["balanced_positive"] += (
                cov["expected"] == cov["observed"] > 0 and cov["open"] == 0
            )
        else:
            counts["bad_coverage"] += 1
    counts["silent"] += row.get("hook_delivery") == "silent"
    counts["output_error"] += row.get("hook_delivery") == "output_error"
    delivery = row.get("knowledge_delivery")
    if isinstance(delivery, dict):
        counts["revision_checks"] += delivery.get("status") == "verify_revision"
        counts["with_evidence"] += (
            type(delivery.get("included")) is int and delivery["included"] > 0
        )
    values = {k: row.get(k) for k in ("duration_ms", "peak_rss_bytes")}
    cpu = row.get("cpu_ms")
    if isinstance(cpu, dict) and cpu and all(type(n) is int and n >= 0 for n in cpu.values()):
        values["cpu_ms"] = sum(cpu.values())
    phases = row.get("phase_timings_ms")
    if isinstance(phases, dict):
        values.update({k + "_ms": phases.get(k) for k in PHASES})
    for key, n in values.items():
        if type(n) is int and n >= 0:
            samples[key].append(n)


def scan(lines, start, end, session=None, expected=(), grace_ms=1000):
    if not 0 <= start < end:
        raise ValueError("use a nonempty half-open interval")
    expected = list(expected)
    known = []
    pins = {key[0] for key in parse_rows(expected, True)[0]} if expected else set()
    counts = defaultdict(Counter)
    samples = defaultdict(lambda: defaultdict(list))
    malformed = matched = 0
    seen = Counter()
    for line in lines:
        try:
            row = json.loads(line)
            if (
                not isinstance(row, dict)
                or type(row.get("ts")) is not int
                or not isinstance(row.get("command"), str)
            ):
                raise ValueError
        except (ValueError, RecursionError):
            malformed += 1
            continue
        if not start <= row["ts"] < end or (
            session is not None and str(row.get("session_id")) != session
        ):
            continue
        matched += 1
        if matched > 250000:
            raise ValueError("narrow the window to at most 250000 observations")
        trace = row.get("knowledge_trace")
        cohort = "unclassified"
        if isinstance(trace, str) and trace in pins:
            # Keep only the allowlisted fields needed for independent outcome checks.
            projected = {
                k: row[k]
                for k in ("command", "ts", "exit", "outcome", "knowledge_trace", "hook_delivery")
                if k in row
            }
            for field in ("knowledge_request", "knowledge_delivery"):
                if isinstance(row.get(field), dict) and row[field]:
                    projected[field] = {
                        "status": row[field].get("status", row.get("outcome", "unknown"))
                    }
            known.append(json.dumps(projected))
            seen[trace] += 1
            cohort = "known_trial"
        cmd = row["command"] if row["command"] in COMMANDS else "other"
        group = cohort + "/" + cmd
        measure(row, counts[group], samples[group])
    return {
        "schema": "command-window/v1",
        "start_ms": start,
        "end_ms": end,
        "observations": matched,
        "malformed_in_input": malformed,
        # No denominator for unclassified traffic. Only the independently
        # enumerated subset can establish end-to-end coverage.
        "host_coverage": None,
        "known_reconciliation": reconcile(expected, known, grace_ms) if pins else None,
        "known_ids": len(pins),
        "missing_known_ids": len(pins) - len(seen),
        "repeated_known_ids": sum(v > 1 for v in seen.values()),
        "groups": {
            g: {"counts": counts[g], "metrics": {k: summarize(v) for k, v in samples[g].items()}}
            for g in sorted(counts)
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("start_ms", type=int)
    parser.add_argument("end_ms", type=int)
    parser.add_argument("--session")
    parser.add_argument("--grace-ms", type=int, default=1000)
    parser.add_argument("--expected", type=Path, action="append", default=[])
    args = parser.parse_args()
    expected = []
    for path in args.expected:
        lines = path.read_bytes().splitlines()
        if not lines:
            parser.error("empty host expectation file")
        expected.extend(lines)
    if args.grace_ms < 0:
        parser.error("invalid grace interval")
    with args.log.open("rb") as f:
        report = scan(f, args.start_ms, args.end_ms, args.session, expected, args.grace_ms)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
