"""Measure a development-only path-diversity challenger. Never update live defaults."""

import argparse
import hashlib
import json
from pathlib import Path


def select(citations, k):
    primary, extra = [], []
    seen = set()
    for c in citations:
        # Keep distinct sections available in the original order as backfill.
        (extra if c["path"] in seen else primary).append(c)
        seen.add(c["path"])
    return (primary + extra)[:k]


def compare(tasks, run):
    from aethyme_eval.retrieval.qualify import check_tasks

    if __package__:
        from .check_stages import bind_tasks
    else:
        from check_stages import bind_tasks
    check_tasks(tasks, ())
    bind_tasks(tasks, run)
    if set(run["results"]) != {t["id"] for t in tasks}:
        raise ValueError("unmatched tasks")
    slots = gained = lost = before = after = displaced = unknown = changed = 0
    for task in tasks:
        result = run["results"][task["id"]]
        if (
            task["revision"] != run["git_head"]
            or task["knowledge_revision"] != result["revision"]
            or result["revision"] != run["revision"]
        ):
            raise ValueError("revision mismatch")
        k = task["k"]
        slots += k
        rows = result["citations"]
        old, new = rows[:k], select(rows, k)
        changed += int(new != old)
        displaced += sum(c not in new for c in old)
        paths = [{task["aliases"].get(c["path"], c["path"]) for c in arm} for arm in (old, new)]
        if (paths[0] | paths[1]) - task["grades"].keys():
            unknown += 1
            continue
        required = {p for p, g in task["grades"].items() if g > 0}
        a, b = [len(required & p) for p in paths]
        before += a
        after += b
        gained += int(b > a)
        lost += int(a > b)
    return {
        "scope": "retired path diagnostic",
        "tasks": len(tasks),
        "changed": changed,
        "displaced_spans": displaced,
        "improved_tasks": gained,
        "worsened_tasks": lost,
        "unjudged_tasks": unknown,
        "precision_before": None if unknown else before / slots,
        "precision_after": None if unknown else after / slots,
        "span_sufficiency": "unknown",
        "release_authorized": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("freeze", type=Path)
    parser.add_argument("summary", type=Path)
    parser.add_argument("--freeze-sha256", required=True)
    args = parser.parse_args()
    freeze = args.freeze.read_bytes()
    run = (args.summary.parent / "candidate.json").read_bytes()
    if (
        hashlib.sha256(freeze).hexdigest() != args.freeze_sha256
        or hashlib.sha256(run).hexdigest()
        != json.loads(args.summary.read_bytes())["candidate_sha256"]
    ):
        parser.error("unverified development input")
    print(json.dumps(compare(json.loads(freeze), json.loads(run)), sort_keys=True))


if __name__ == "__main__":
    main()
