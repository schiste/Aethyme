"""Local replay of labelled Playground change events."""

import hashlib
import json
import re
import sys
from pathlib import Path

from . import evaluate


def replay(frozen, run):
    case = json.loads(frozen)
    if run["kind"] != "labelled" or run["sha256"] != hashlib.sha256(frozen).hexdigest():
        raise ValueError("expected frozen labelled run")
    if not case["playground"].startswith("Playground/") or case["independent_review"] is not True:
        raise ValueError("unreviewed or out of scope")
    if not case["diff"].startswith("diff --git ") or not re.fullmatch(
        "[0-9a-f]{40}", case["revision"]
    ):
        raise ValueError("unbound diff")
    events = case["timeline"]
    if len({event["actor"] for event in events}) < 2:
        raise ValueError("need multiple actors")
    for i, event in enumerate(events):
        if event["step"] != i or not all(
            event[key]
            for key in [
                "intent",
                "scope",
                "visibility",
                "relationship",
                "decision",
                "resource_class",
            ]
        ):
            raise ValueError("missing timeline context")
    return evaluate(events, run["predictions"])


if __name__ == "__main__":
    freeze, predictions = sys.argv[1:]
    print(
        json.dumps(
            replay(Path(freeze).read_bytes(), json.loads(Path(predictions).read_bytes())),
            sort_keys=True,
        )
    )
