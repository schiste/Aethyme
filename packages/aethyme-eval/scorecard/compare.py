"""Paired bootstrap comparison of two engines, from one result file or two."""

from __future__ import annotations

import random
import statistics

from .metrics import METRICS

RESAMPLES = 4000
QUALITY = tuple(m for m in METRICS if m != "ceil")


def interval(diffs: list[float], seed: str) -> tuple[float, float]:
    """95% percentile bootstrap interval of the mean paired difference."""
    rng = random.Random(seed)
    means = sorted(statistics.fmean(rng.choices(diffs, k=len(diffs))) for _ in range(RESAMPLES))
    return means[int(0.025 * RESAMPLES)], means[int(0.975 * RESAMPLES) - 1]


def pairs(old: list[dict], new: list[dict], old_label: str, new_label: str) -> dict:
    """Records of both engines for the same question, grouped by suite."""
    before = {(r["suite"], r["id"]): r for r in old if r["label"] == old_label}
    out: dict[str, list] = {}
    for record in new:
        other = before.get((record["suite"], record["id"]))
        if record["label"] != new_label or other is None:
            continue
        usable = [r.get("covered", True) and r["error"] != "unsupported" for r in (other, record)]
        if all(usable):
            out.setdefault(record["suite"], []).append((other, record))
    return out


def judge_metric(matched: list, level: str, metric: str, seed: str) -> dict:
    diffs = [new[level][metric] - old[level][metric] for old, new in matched]
    low, high = interval(diffs, seed)
    if not any(diffs):
        verdict = "same"
    elif high < -1e-9:
        verdict = "FELL"
    elif low > 1e-9:
        verdict = "rose"
    else:
        verdict = "noise"
    return {
        "level": level, "metric": metric, "old": statistics.fmean(o[level][metric] for o, _ in matched),
        "diff": statistics.fmean(diffs), "low": low, "high": high, "verdict": verdict,
    }


def compare(old: list[dict], new: list[dict], old_label: str, new_label: str) -> dict:
    """Per suite: every quality metric's verdict, the time difference and a headline flag."""
    out = {}
    for suite, matched in pairs(old, new, old_label, new_label).items():
        rows = [
            judge_metric(matched, level, metric, f"{suite}:{level}:{metric}")
            for level in ("file", "lines")
            for metric in QUALITY
            if not (suite == "brief" and metric in ("hit8", "r8"))
        ]
        fell = [f"{r['level']} {r['metric']}" for r in rows if r["verdict"] == "FELL"]
        if fell:
            flag = "FELL SIGNIFICANTLY: " + ", ".join(fell)
        elif all(r["verdict"] == "same" for r in rows):
            flag = "NOTHING MOVED"
        elif any(r["verdict"] == "rose" for r in rows):
            flag = "improved"
        else:
            flag = "no significant change"
        seconds = [n["wall"] - o["wall"] for o, n in matched]
        out[suite] = {
            "n": len(matched), "flag": flag, "rows": rows,
            "seconds": [statistics.fmean(seconds), *interval(seconds, f"{suite}:seconds")],
        }
    return out
