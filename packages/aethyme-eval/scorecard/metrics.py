"""Per-question scores and their aggregates."""

from __future__ import annotations

import statistics

from aethyme_eval.stats import nearest_rank

DEPTH = 25
# ``all3`` is ``all8`` for briefs, which return at most three citations.
METRICS = ("hit1", "hit3", "hit8", "hit25", "p3", "r8", "mrr", "ceil", "all8", "all3")


def overlaps(spans: list, ranges: list) -> bool:
    return any(start <= hi and end >= lo for start, end in spans for lo, hi in ranges)


def scores(flags: list[bool], found: list[int], relevant: int, possible: int) -> dict:
    """``flags``: whether each ranked result is right. ``found``: new accepted files per result."""
    rank = next((i + 1 for i, right in enumerate(flags[:DEPTH]) if right), 0)
    return {
        "hit1": int(0 < rank <= 1),
        "hit3": int(0 < rank <= 3),
        "hit8": int(0 < rank <= 8),
        "hit25": int(rank > 0),
        "p3": sum(flags[:3]) / 3,
        "r8": sum(found[:8]) / relevant,
        "mrr": 1 / rank if rank else 0.0,
        "ceil": min(3, possible) / 3,
    }


def judge(items: list, truth: dict, merge: bool = True, primary: dict | None = None) -> dict:
    """File and line scores of ranked ``(path, spans)`` items against ``{path: ranges}``.

    With ``merge``, one path is one result and keeps every span returned for it.
    Without it, each passage is a result, as ``knowledge brief`` returns them.
    ``all8``: every ``primary`` file (default: every accepted one) is in the first 8.
    """
    primary = primary or truth
    merged: dict[str, list] = {}
    for path, spans in items:
        merged.setdefault(path, []).extend(spans)
    out = {}
    for level in ("file", "lines"):
        listed = list(merged.items()) if merge or level == "file" else items
        flags, found, seen = [], [], set()
        for path, spans in listed:
            right = path in truth and (level == "file" or overlaps(spans, truth[path]))
            flags.append(right)
            found.append(int(right and path not in seen))
            if right:
                seen.add(path)
        out[level] = scores(flags, found, len(truth), len(truth))
        reached = {
            path
            for path, spans in listed[:8]
            if path in primary and (level == "file" or overlaps(spans, primary[path]))
        }
        out[level]["all8"] = int(len(reached) == len(primary))
    return out


def aggregate(records: list[dict]) -> dict:
    """Means over scored questions; uncovered and unsupported ones are only counted."""
    scored = [r for r in records if r.get("covered", True) and r.get("error") != "unsupported"]
    out = {
        "n": len(scored),
        "uncovered": sum(not r.get("covered", True) for r in records),
        "unsupported": sum(r.get("error") == "unsupported" for r in records),
        "errors": sum(bool(r.get("error")) and r["error"] != "unsupported" for r in records),
    }
    if scored:
        walls = sorted(r["wall"] for r in scored)
        out["median_s"] = round(statistics.median(walls), 3)
        out["p90_s"] = round(nearest_rank(walls, 90), 3)
        for level in ("file", "lines"):
            out[level] = {
                m: round(statistics.mean(r[level][m] for r in scored), 3)
                for m in METRICS
                if m in scored[0][level]
            }
    return out
