"""Empirical intervals from deterministic task resampling."""

import random

from .knowledge import METRICS


def ratios(rows):
    successes = sum(r["success"] for r in rows)
    agent = [r.get("agent_ms") for r in rows]
    cost = [r.get("provider_micro_usd") for r in rows]
    return {
        "completion": successes / len(rows),
        "successes_per_agent_hour": successes * 3600000 / sum(agent) if all(agent) else None,
        "micro_usd_per_success": sum(cost) / successes if successes and None not in cost else None,
    }


def summarize(rows):
    result = {"tasks": len(rows), "successes": sum(r["success"] for r in rows)}
    for metric in METRICS:
        values = [r[metric] for r in rows if r.get(metric) is not None]
        result[metric] = {
            "samples": len(values),
            "unknown": len(rows) - len(values),
            "total": sum(values) if values else None,
        }
    rng = random.Random(2467)
    samples = [ratios(rng.choices(rows, k=len(rows))) for _ in range(500)]
    for key, value in ratios(rows).items():
        draws = sorted(row[key] for row in samples if row[key] is not None)
        interval = [draws[12], draws[487]] if len(draws) == 500 and len(rows) >= 5 else None
        result[key] = {"estimate": value, "bootstrap_95": interval}
    return result
