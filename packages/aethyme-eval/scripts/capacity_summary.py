"""Aggregate simulated workload without exposing task IDs or content."""

import math
from collections import Counter


def quantiles(values):
    ordered = sorted(values)
    return {
        label: ordered[math.ceil(len(ordered) * q) - 1] if ordered else None
        for label, q in (("p50", 0.50), ("p95", 0.95), ("p99", 0.99))
    }


def summarize(rows, clients, rounds, elapsed):
    counts = Counter(row["outcome"] for row in rows)
    completed = counts["verified"]
    success_by_client = Counter(row["client"] for row in rows if row["outcome"] == "verified")
    completion = [success_by_client[i] / rounds for i in range(clients)]
    return {
        "planned": clients * rounds,
        "counts": dict(counts),
        "verified_per_second": completed / elapsed if elapsed else None,
        "latency_ms": {
            name: quantiles([row[name] * 1000 for row in rows if row.get(name) is not None])
            for name in ("dispatch", "queue", "service", "total")
        },
        "verified_latency_ms": {
            name: quantiles([row[name] * 1000 for row in rows if row["outcome"] == "verified"])
            for name in ("dispatch", "queue", "service", "total")
        },
        "fairness": {
            "jain_verified_completion_fraction": sum(completion) ** 2
            / (clients * sum(x * x for x in completion))
            if completed
            else None,
            "clients_with_no_verified_reply": completion.count(0),
            "min_verified_fraction": min(completion),
            "max_verified_fraction": max(completion),
        },
        "successful_recoveries": sum(row.get("recovery", False) for row in rows),
    }
