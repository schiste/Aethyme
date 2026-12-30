"""Paired bootstrap comparison of two engines, and the guards against invalid runs."""

from __future__ import annotations

import statistics

from .engines import load_heldout
from .metrics import METRICS

QUALITY = tuple(m for m in METRICS if m != "ceil")
MAX_ERROR_SHARE = 0.1


def invalid_runs(records: list[dict]) -> dict:
    """``{(suite, engine): reason}`` where errors make the scores meaningless."""
    groups: dict[tuple, list] = {}
    for record in records:
        groups.setdefault((record["suite"], record["label"]), []).append(record)
    out = {}
    for key, rows in groups.items():
        if all(r["error"] == "unsupported" for r in rows):
            continue  # the release lacks the feature, which the tables say
        errors = sum(bool(r["error"]) for r in rows)
        if errors > MAX_ERROR_SHARE * len(rows):
            out[key] = f"{errors} of {len(rows)} questions failed for {key[1]}"
    return out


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
    (low, high), _ = load_heldout().paired_bootstrap(diffs, seed)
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
    broken = [(invalid_runs(old), old_label), (invalid_runs(new), new_label)]
    out = {}
    for suite, matched in pairs(old, new, old_label, new_label).items():
        rows = [
            judge_metric(matched, level, metric, f"{suite}:{level}:{metric}")
            for level in ("file", "lines")
            for metric in QUALITY
            if all(metric in old_r[level] and metric in new_r[level] for old_r, new_r in matched)
            and not (suite == "brief" and metric in ("hit8", "hit25", "r8"))
        ]
        fell = [f"{r['level']} {r['metric']}" for r in rows if r["verdict"] == "FELL"]
        reasons = [found[suite, label] for found, label in broken if (suite, label) in found]
        if not any(record["file"]["mrr"] for pair in matched for record in pair):
            reasons.append("neither engine found anything on any question")
        if reasons:
            flag = "INVALID: " + "; ".join(reasons)
        elif fell:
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
            "seconds": [statistics.fmean(seconds), *load_heldout().paired_bootstrap(seconds, f"{suite}:seconds")[0]],
        }
    return out
