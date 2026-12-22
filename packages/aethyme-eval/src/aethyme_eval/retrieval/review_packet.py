"""Prepare an ungraded human worksheet without revealing arms or prior judgments."""

import argparse
import hashlib
import json
from pathlib import Path

from .qualify import check_tasks, collected


def worksheet(frozen, baseline, candidate):
    tasks = json.loads(frozen)
    check_tasks(tasks, ())
    arms = (baseline, candidate)
    collected(tasks, arms)
    rows = []
    for task in tasks:
        # Include distractors and previously judged paths even if neither arm returned them.
        paths = set(task["grades"])
        for arm in arms:
            for citation in arm["results"][task["id"]]["citations"]:
                if citation.get("audience") != "public" or citation.get("origin") != "declared":
                    raise ValueError("non-public or unverified citation")
                paths.add(citation["path"])
        rows.append({
            "id": task["id"],
            "question": task["question"],
            "playground": task["playground"],
            "revision": task["revision"],
            "grades": dict.fromkeys(sorted(paths)),
            "evidence": {},
            "answers": [],
        })
    return {
        "freeze_sha256": hashlib.sha256(frozen).hexdigest(),
        "status": "awaiting_review",
        "release_authorized": False,
        "tasks": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("freeze", "baseline", "candidate"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    packet = worksheet(
        args.freeze.read_bytes(),
        json.loads(args.baseline.read_bytes()),
        json.loads(args.candidate.read_bytes()),
    )
    print(json.dumps(packet, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
