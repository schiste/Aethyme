"""Deterministic stratified group-level paired estimates."""

import math
import random
from collections import defaultdict
from statistics import fmean

DRAWS = 1000


def percentile(values, proportion):
    ordered = sorted(values)
    return ordered[max(0, math.ceil(len(ordered) * proportion) - 1)] if ordered else None


def bootstrap(strata, seed, *, latency=False):
    """Within each stratum, resample entire pairs at the original stratum size."""
    if not strata:
        return None
    rng = random.Random(seed)
    draws = [[], []] if latency else [[]]
    for _ in range(DRAWS):
        sample = [
            pair
            for stratum in sorted(strata)
            for pair in rng.choices(strata[stratum], k=len(strata[stratum]))
        ]
        if latency:
            for index, q in enumerate((0.95, 0.99)):
                baseline = percentile([a for a, _ in sample], q)
                if not baseline:
                    return None
                draws[index].append(percentile([b for _, b in sample], q) / baseline)
        else:
            draws[0].append(fmean((b - a) * 100 for a, b in sample))
    return [[percentile(values, 0.025), percentile(values, 0.975)] for values in draws]


def summarize_metric(rows, metric, seed, minimum):
    strata = defaultdict(list)
    for group, pair in rows:
        if metric == "recall" and not group["recall_applicable"]:
            continue
        if pair is None or any(
            pair[arm] is None or pair[arm][metric] is None for arm in ("baseline", "candidate")
        ):
            continue
        strata[group["stratum"]].append((pair["baseline"][metric], pair["candidate"][metric]))
    eligible = sum(metric != "recall" or group["recall_applicable"] for group, _ in rows)
    values = [pair for stratum in sorted(strata) for pair in strata[stratum]]
    complete = len(values)
    result = {
        "eligible": eligible,
        "pairs": complete,
        "unknown": eligible - complete,
        "strata": {key: len(value) for key, value in sorted(strata.items())},
    }
    if metric in ("success", "recall"):
        result.update(
            baseline_pp=fmean(a * 100 for a, _ in values) if values else None,
            candidate_pp=fmean(b * 100 for _, b in values) if values else None,
            delta_pp=fmean((b - a) * 100 for a, b in values) if values else None,
            gains=sum(b > a for a, b in values),
            losses=sum(b < a for a, b in values),
            ci95_delta_pp=None,
        )
        if complete >= minimum and complete == eligible:
            result["ci95_delta_pp"] = bootstrap(strata, seed)[0]
    elif metric == "latency_ms":
        bounds = (
            bootstrap(strata, seed, latency=True)
            if complete >= minimum and complete == eligible
            else None
        )
        for index, q in enumerate((0.95, 0.99)):
            baseline = percentile([a for a, _ in values], q)
            candidate = percentile([b for _, b in values], q)
            result[f"p{int(q * 100)}"] = {
                "baseline": baseline,
                "candidate": candidate,
                "ratio": candidate / baseline if baseline else None,
                "ratio_ci95": bounds[index] if bounds else None,
            }
    else:
        baseline, candidate = sum(a for a, _ in values), sum(b for _, b in values)
        if metric in ("tokens", "cost"):
            success_counts = [
                sum(
                    pair[arm]["success"]
                    for _, pair in rows
                    if pair is not None
                    and pair[arm] is not None
                    and pair[arm]["success"] is not None
                )
                for arm in ("baseline", "candidate")
            ]
            success_known = all(
                pair is not None
                and all(
                    pair[arm] is not None and pair[arm]["success"] is not None
                    for arm in ("baseline", "candidate")
                )
                for _, pair in rows
            )
            baseline = (
                baseline / success_counts[0]
                if success_counts[0] and success_known and complete == eligible
                else None
            )
            candidate = (
                candidate / success_counts[1]
                if success_counts[1] and success_known and complete == eligible
                else None
            )
        result.update(
            baseline=baseline,
            candidate=candidate,
            ratio=candidate / baseline
            if baseline and candidate is not None and complete == eligible
            else None,
        )
    return result


def diagnose(metrics, thresholds):
    rejected, unknown, warnings, exceptions = [], [], [], []
    minimum = thresholds["minimum_paired_samples_per_slice"]
    for metric, threshold_key in (
        ("success", "task_success_lower_delta_pp_min"),
        ("recall", "required_evidence_recall_lower_delta_pp_min"),
    ):
        row = metrics[metric]
        interval = row["ci95_delta_pp"]
        if metric == "recall" and row["eligible"] == 0:
            continue
        if row["unknown"] or row["pairs"] < minimum or interval is None:
            unknown.append(metric)
        elif interval[1] < thresholds[threshold_key]:
            rejected.append(metric)
        elif interval[0] < thresholds[threshold_key]:
            unknown.append(metric)
    quality = metrics["success"]["delta_pp"]
    for name in ("p95", "p99"):
        row = metrics["latency_ms"][name]
        bounds = row["ratio_ci95"]
        if bounds is None:
            unknown.append(name)
        elif bounds[1] > thresholds["latency_ratio_stop"]:
            rejected.append(name)
        elif bounds[1] > thresholds["latency_ratio_warn"]:
            warnings.append(name)
    for metric, prefix in (
        ("tokens", "token"),
        ("cost", "cost"),
        ("duration_ms", "duration"),
    ):
        ratio = metrics[metric]["ratio"]
        if ratio is None or metrics[metric]["pairs"] < minimum:
            unknown.append(metric)
        elif ratio > thresholds[f"{prefix}_ratio_stop"]:
            if quality is not None and quality >= thresholds["quality_tradeoff_points"]:
                exceptions.append(metric)
            else:
                rejected.append(metric)
        elif ratio > thresholds[f"{prefix}_ratio_warn"]:
            warnings.append(metric)
    return {
        "status": "rejected"
        if rejected
        else "inconclusive"
        if unknown
        else "qualifies_diagnostics",
        "rejected": rejected,
        "unknown": unknown,
        "warnings": warnings,
        "quality_exceptions": exceptions,
    }
