"""Generate one aggregate for the C8 reader from independently scored tasks."""

import argparse
import json
from pathlib import Path

from .paired import compare
from .qualify import check_tasks, collected

METRICS = ("precision", "recall", "candidate_recall", "ndcg", "grounded_answer", "unsafe")
UNOBSERVABLE = ("candidate_recall", "grounded_answer", "unsafe")


def report(frozen, baseline, candidate, split, *, rank_only=False):
    tasks = json.loads(frozen)
    if rank_only:
        if split != "heldout":
            raise ValueError("rank-only collection requires heldout split")
        check_tasks(tasks, ())
        paired = collected(tasks, (baseline, candidate))
        scope = "returned_paths"
    else:
        paired = compare(frozen, baseline, candidate, split)
        scope = "grounded"
    selected = [task for task in tasks if task["split"] == split]
    cutoffs = {task["k"] for task in selected}
    if len(cutoffs) != 1:
        raise ValueError("use one retrieval cutoff per report")
    unknown = {
        "n": 0,
        "unknown": len(selected),
        "coverage": 0.0,
        "baseline": None,
        "candidate": None,
        "delta": None,
        "ci95": None,
    }
    return {
        "schema_version": "aethyme-retrieval-monitor-v1",
        "split": split,
        "scope": scope,
        "k": cutoffs.pop(),
        "metrics": {
            key: unknown if rank_only and key in UNOBSERVABLE else paired["all"][key]
            for key in METRICS
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("split", choices=["tuning", "heldout", "operator"])
    for name in ("freeze", "baseline", "candidate"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--rank-only", action="store_true", help="Use blinded collector outputs")
    args = parser.parse_args()
    try:
        output = report(
            args.freeze.read_bytes(),
            json.loads(args.baseline.read_bytes()),
            json.loads(args.candidate.read_bytes()),
            args.split,
            rank_only=args.rank_only,
        )
    except (ValueError, TypeError, KeyError, OSError, AttributeError, IndexError) as err:
        parser.error(f"invalid monitor input ({type(err).__name__})")
    print(json.dumps(output, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
