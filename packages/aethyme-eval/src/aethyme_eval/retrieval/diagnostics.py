"""Offline diagnostic replay only. Never infer approval or emit prompts, paths or answers."""

import argparse
import hashlib
import json
from pathlib import Path

from .paired import summarize
from .qualify import check_tasks, collected


def _score(task, result):
    k, aliases, grades = task["k"], task["aliases"], task["grades"]
    paths = [aliases.get(c["path"], c["path"]) for c in result["citations"]]
    relevant = {p for p, g in grades.items() if g}
    known = bool(relevant) and all(p in grades for p in paths[:k])
    ranked = [aliases.get(p, p) for p in result["ranked"][:k]]
    judged = known and all(p in grades for p in ranked)
    return {
        "first_relevant": int(bool(paths) and paths[0] in relevant)
        if relevant and (not paths or paths[0] in grades)
        else None,
        "visible_path_precision": len(set(paths[:k]) & relevant) / k if known else None,
        "distinct_path_precision": len(set(ranked) & relevant) / k if judged else None,
        "repeated_path_slots": len(paths[:k]) - len(set(paths[:k])),
        "unfilled_slots": max(0, k - len(paths)),
        "partial": int(result["status"] == "partial"),
    }


def diagnose(freeze, left, right, digest):
    if hashlib.sha256(freeze).hexdigest() != digest:
        raise ValueError("unexpected frozen judgments")
    tasks = json.loads(freeze)
    check_tasks(tasks, ())
    collected(tasks, (left, right))
    rows = [[_score(t, arm["results"][t["id"]]) for arm in (left, right)] for t in tasks]
    metrics = summarize(rows)
    for name, stats in metrics.items():
        changes = [b[name] - a[name] for a, b in rows if None not in (a[name], b[name])]
        stats["decreased"] = sum(x < 0 for x in changes)
        stats["increased"] = sum(x > 0 for x in changes)
    k = tasks[0]["k"]
    caps = [min(k, sum(g > 0 for g in t["grades"].values())) for t in tasks]
    return {
        "schema_version": "retrieval-diagnostics-v1",
        "scope": "diagnostic_replay_only",
        "freeze_sha256": digest,
        "binary_sha256": [arm["binary_sha256"] for arm in (left, right)],
        "k": k,
        "questions": len(rows),
        "judged_relevant_slots": sum(caps),
        "judged_precision_ceiling": sum(caps) / (k * len(tasks)) if all(caps) else None,
        "metrics": metrics,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("freeze", "baseline", "candidate"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--freeze-sha256", required=True)
    args = parser.parse_args()
    print(
        json.dumps(
            diagnose(
                args.freeze.read_bytes(),
                json.loads(args.baseline.read_bytes()),
                json.loads(args.candidate.read_bytes()),
                args.freeze_sha256,
            ),
            sort_keys=True,
            allow_nan=False,
        )
    )


if __name__ == "__main__":
    main()
