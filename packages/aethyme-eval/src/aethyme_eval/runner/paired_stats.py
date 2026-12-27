"""Small-sample summaries: per-arm spread and paired differences with an interval."""

from __future__ import annotations

import random
import statistics
from dataclasses import asdict

from ..stats import nearest_rank, summarize_values


def spread(values: list) -> dict:
    """Median and quartiles of the known values, with how many were unknown."""
    known = sorted(v for v in values if v is not None)
    result = {
        k: v
        for k, v in asdict(summarize_values(known)).items()
        if k in ("n", "median", "q1", "q3", "minimum", "maximum")
    }
    result["p90"] = nearest_rank(known) if known else None
    result["unknown"] = len(values) - len(known)
    return result


def difference(pairs: list, seed: int = 19, draws: int = 4000) -> dict:
    """Mean of `treatment - control` with a seeded 95% percentile bootstrap interval."""
    known = [b - a for a, b in pairs if a is not None and b is not None]
    result = {
        "pairs": len(known),
        "dropped_unknown": len(pairs) - len(known),
        "mean": None,
        "median": None,
        "ci95": None,
    }
    if not known:
        return result
    result.update(mean=statistics.fmean(known), median=statistics.median(known))
    if len(known) > 1:
        rng = random.Random(seed)
        means = sorted(statistics.fmean(rng.choices(known, k=len(known))) for _ in range(draws))
        result["ci95"] = [means[int(draws * 0.025)], means[int(draws * 0.975) - 1]]
    return result
