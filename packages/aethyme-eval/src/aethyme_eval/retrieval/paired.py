"""Paired, task-level percentile bootstrap. No per-task answer output."""

import hashlib
import json
import random
import re
from collections import defaultdict
from statistics import fmean

from . import grounding, ranking


def interval(deltas):
    n = len(deltas)
    if n < 30:
        return None
    rng = random.Random(2464)
    draws = sorted(fmean(rng.choices(deltas, k=n)) for _ in range(1000))
    return [draws[24], draws[974]]


def summarize(rows):
    report = {}
    for metric in rows[0][0]:
        pairs = [(a[metric], b[metric]) for a, b in rows if None not in (a[metric], b[metric])]
        deltas = [b - a for a, b in pairs]
        report[metric] = {
            "n": len(pairs),
            "unknown": len(rows) - len(pairs),
            "coverage": len(pairs) / len(rows),
            "baseline": fmean(a for a, _ in pairs) if pairs else None,
            "candidate": fmean(b for _, b in pairs) if pairs else None,
            "delta": fmean(deltas) if pairs else None,
            "ci95": interval(deltas),
        }
    return report


def compare(frozen, baseline, candidate, split):
    digest = hashlib.sha256(frozen).hexdigest()
    tasks = json.loads(frozen)
    if split not in ("tuning", "heldout", "operator") or any(
        run["split"] != split or run["sha256"] != digest for run in (baseline, candidate)
    ):
        raise ValueError("freeze mismatch")
    ids = set()
    prompts = set()
    slices = defaultdict(list)
    for t in tasks:
        prompt = (t["playground"], t["question"].strip().casefold())
        if (
            not t["playground"].startswith("Playground/")
            or not re.fullmatch("[a-f0-9]{40}", t["revision"])
            or t["id"] in ids
            or prompt in prompts
        ):
            raise ValueError("invalid or duplicate task")
        ids.add(t["id"])
        prompts.add(prompt)
        if t["split"] != split:
            continue
        scores = []
        for run in baseline, candidate:
            r = run["results"][t["id"]]
            if r["revision"] != t["revision"]:
                raise ValueError("revision mismatch")
            scores.append(ranking(t, r, t["k"]) | grounding(t, r))
        for label in set(t["slices"]) | {"all"}:
            slices[label].append(scores)
    selected = {t["id"] for t in tasks if t["split"] == split}
    if not selected or any(set(run["results"]) != selected for run in (baseline, candidate)):
        raise ValueError("incomplete or mixed split")
    return {s: summarize(rows) for s, rows in slices.items()}
