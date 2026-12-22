"""Private development scorer. Only aggregates leave the operator directory."""

import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path


def paths(rows, aliases):
    return [aliases.get(path, path) for path, start, end, ident in rows]


def bind_tasks(tasks, run):
    manifest = {
        "schema_version": 1,
        "git_head": run["git_head"],
        "revision": run["revision"],
        "tasks": [{"id": t["id"], "question": t["question"]} for t in tasks],
    }
    raw = json.dumps(manifest, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != run["manifest_sha256"]:
        raise ValueError("the label freeze does not match the ordered blind tasks")


def score(tasks, run, stages):
    counts = Counter()
    tasks_seen = set()
    cutoff = tasks[0]["k"]
    for task, stage in zip(tasks, stages, strict=True):
        ident = task["id"]
        if ident in tasks_seen or task["k"] != cutoff or cutoff < 1:
            raise ValueError("invalid task set")
        tasks_seen.add(ident)
        expected = run["results"][ident]
        if (
            stage["revision"] != task["knowledge_revision"]
            or stage["revision"] != expected["revision"]
            or task["revision"] != run["git_head"]
            or stage["revision"] != run["revision"]
        ):
            raise ValueError("stale comparison")
        control = [
            [r[k] for k in ("path", "start_line", "end_line", "id")] for r in expected["citations"]
        ]
        if stage["control"]["shown"] != control:
            raise ValueError("engine probe diverges from client")
        alias = task["aliases"]
        relevant = {k for k, g in task["grades"].items() if g > 0}
        if not relevant:
            raise ValueError("positive retrieval diagnostic only")
        counts["eligible_slots"] += min(len(relevant), cutoff)
        counts["required_paths"] += len(relevant)
        visible = set(paths(stage["visible"], alias))
        counts["absent_from_visible"] += len(relevant - visible)
        for arm in ("control", "experiment"):
            data = stage[arm]
            candidates = paths(data["candidates"], alias)
            shown = paths(data["shown"], alias)
            if data["truncated"] is not False or not set(shown) <= set(candidates) <= visible:
                raise ValueError("incomplete or inconsistent candidate trace")
            key = arm + "_"
            counts[key + "candidate_hits"] += len(set(candidates) & relevant)
            counts[key + "candidate_misses"] += len((relevant & visible) - set(candidates))
            counts[key + "below_cutoff"] += len(
                (set(candidates) & relevant) - set(candidates[:cutoff])
            )
            counts[key + "projection_losses"] += len(
                (set(candidates[:cutoff]) & relevant) - set(shown[:cutoff])
            )
            counts[key + "visible_hits"] += len(set(shown[:cutoff]) & relevant)
            counts[key + "unjudged_slots"] += sum(p not in task["grades"] for p in shown[:cutoff])
            counts[key + "repeated_slots"] += len(shown[:cutoff]) - len(set(shown[:cutoff]))
    if set(run["results"]) != tasks_seen:
        raise ValueError("task mismatch")
    slots = len(tasks) * cutoff
    return {
        "scope": "positive development paths only",
        "tasks": len(tasks),
        "k": cutoff,
        "slots": slots,
        "ceiling": counts["eligible_slots"] / slots,
        "counts": dict(counts),
        "candidate_micro_recall": {
            arm: counts[arm + "_candidate_hits"] / counts["required_paths"]
            for arm in ("control", "experiment")
        },
        "visible_precision": {
            arm: counts[arm + "_visible_hits"] / slots
            if not counts[arm + "_unjudged_slots"]
            else None
            for arm in ("control", "experiment")
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("freeze", type=Path)
    parser.add_argument("summary", type=Path)
    parser.add_argument("--freeze-sha256", required=True)
    args = parser.parse_args()
    base = args.summary.parent
    summary = json.loads(args.summary.read_bytes())
    inputs = []
    for path, sha in (
        (args.freeze, args.freeze_sha256),
        (base / "candidate.json", summary["candidate_sha256"]),
        (base / "stages.jsonl", summary["stages_sha256"]),
    ):
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != sha:
            parser.error("unverified input")
        inputs.append(raw)
    bind_tasks(json.loads(inputs[0]), json.loads(inputs[1]))
    print(
        json.dumps(
            score(
                json.loads(inputs[0]),
                json.loads(inputs[1]),
                map(json.loads, inputs[2].splitlines()),
            ),
            sort_keys=True,
        )
    )


if __name__ == "__main__":
    main()
