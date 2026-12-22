"""Small deterministic paired statistics for qualification gates."""

from __future__ import annotations

import random
import statistics
from typing import Any


def paired_mean_interval(
    differences: list[float],
    *,
    seed: int,
    replicates: int,
) -> dict[str, Any]:
    """Return a seeded percentile bootstrap interval for paired mean deltas."""
    if not differences or replicates < 100:
        raise ValueError("paired interval needs observations and at least 100 replicates")
    rng = random.Random(seed)
    means = sorted(
        statistics.fmean(rng.choices(differences, k=len(differences)))
        for _ in range(replicates)
    )
    low_index = int(0.025 * (replicates - 1))
    high_index = int(0.975 * (replicates - 1))
    return {
        "n": len(differences),
        "replicates": replicates,
        "seed": seed,
        "mean": statistics.fmean(differences),
        "ci95": [means[low_index], means[high_index]],
    }
