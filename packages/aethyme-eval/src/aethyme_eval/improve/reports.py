"""Read the sentinel and M1 report formats without importing candidate code."""

import json
import math

from ..stats import METRICS
from ._captures import canonical
from .quality import GUARDS, assess, measure


def number(x):
    if type(x) not in (int, float) or not math.isfinite(x) or x < 0:
        raise ValueError("invalid numeric field")
    return x


def opportunities(report):
    if report["schema_version"] != "aethyme-eval-comparison-v1":
        raise ValueError("sentinel version")
    rows = []
    for index, row in enumerate(report["rows"]):
        if row["status"] in ("warn", "fail"):
            ratios = [
                number(row[k])
                for k in ("cost_ratio", "duration_ratio", "token_ratio")
                if row.get(k) is not None
            ]
            rows.append(
                {
                    "row": index,
                    "severity": row["status"],
                    "worst_ratio": max(ratios, default=0),
                    "samples": number(row["current_n"]),
                }
            )
    return sorted(rows, key=lambda r: (r["severity"] != "fail", -r["worst_ratio"], -r["samples"]))


def judge(plan, report, baseline):
    # #2464 estimates are paired. Preserve the interval instead of subtracting arm summaries.
    metric = report["retrieval"]["all"][plan["primary"]]
    if metric["baseline"] != baseline:
        raise ValueError("baseline changed")
    n = number(metric["n"])
    missing = number(metric["unknown"])
    if (
        type(n) is not int
        or type(missing) is not int
        or (metric["delta"] is not None and not -1 <= metric["delta"] <= 1)
    ):
        raise ValueError("invalid metric")
    if not n and metric["delta"] is not None or n and metric["delta"] is None:
        raise ValueError("missing delta")
    ci = metric["ci95"]
    unknown = bool(missing or n < 30 or ci is None)
    if ci is not None:
        low, high = ci
        if not -1 <= low <= high <= 1:
            raise ValueError("bad interval")
    sentinel = report["sentinel"]
    issues = opportunities(sentinel)
    summary = sentinel["summary"]
    if summary["total"] != len(sentinel["rows"]):
        raise ValueError("sentinel count")
    unknown |= bool(
        not summary["total"]
        or any(row["status"] != "pass" for row in sentinel["rows"])
        or summary["missing_baseline"]
        or summary["environment_drift"]
        or summary["warn"]
    )
    maintenance = report["maintenance"]
    profile = report["profile"]
    agent = report["agent"]
    unknown |= bool(
        maintenance["coverage"] != 1 or not maintenance["events"] or agent["decision"] != "accept"
    )
    unknown |= bool(
        not profile["rows"]
        or profile["samples"] != len(profile["rows"])
        or any(row["coverage"] != 1 or row["warning"] for row in profile["rows"])
    )
    regressed = bool(
        summary["fail"]
        or any(i["severity"] == "fail" for i in issues)
        or agent["decision"] == "reject"
        or maintenance["false_blocks"]
        or maintenance["missed_violations"]
    )
    quality, slices, uncertain, loss = assess(report["retrieval"])
    unknown |= uncertain
    if regressed or loss or (ci is not None and n >= 30 and high < 0):
        outcome = "regressed"
    elif unknown or low <= plan["minimum_gain"]:
        outcome = "inconclusive"
    else:
        outcome = "improved"
    return {
        "decision": outcome,
        "quality": quality,
        "regressed_slices": slices,
        "samples": n,
        "unknown": missing,
        "coverage": n / (n + missing) if n + missing else None,
        "guardrails_unknown": unknown,
        "physical_unknown": (
            profile["source"] != "physical"
            or profile["qualified"] is not True
            or profile.get("unknown_physical_metrics") != []
        ),
        "delta": metric["delta"],
    }


def measurements(report, primary):
    """Identify observations, independent of paths, annotations and row order.

    A new guardrail verdict on the same samples is not a second measurement.
    Older sentinel rows carry only ratios instead of current metric medians.
    """
    rows = []
    for row in report["sentinel"]["rows"]:
        current = row.get("current") or {}
        observed = {k: current.get(k) for k in METRICS if k in current} or {
            key: row.get(key)
            for key in ("cost_ratio", "duration_ratio", "token_ratio", "quality_delta")
        }
        key = row.get("key")
        if isinstance(key, dict):
            key = [key.get(k) for k in ("model", "target", "eval_type", "scenario", "condition")]
        sample = canonical((key, row.get("current_n"), observed))
        rows.append(json.dumps(sample, sort_keys=True, allow_nan=False))
    retrieval = []
    for name, metrics in report["retrieval"].items():
        values = {key: measure(metrics.get(key)) for key in (*GUARDS, primary)}
        # Keep aggregate and slice observations separate without trusting slice labels.
        sample = canonical((name == "all", values))
        retrieval.append(json.dumps(sample, sort_keys=True, allow_nan=False))
    return {"sentinel": sorted(rows), "retrieval": sorted(retrieval)}
