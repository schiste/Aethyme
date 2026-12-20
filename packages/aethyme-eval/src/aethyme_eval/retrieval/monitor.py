"""Generate one aggregate for the C8 reader from independently scored tasks."""

import json
import sys
from pathlib import Path

from .paired import compare

METRICS = ("precision", "recall", "candidate_recall", "ndcg", "grounded_answer", "unsafe")


def report(frozen, baseline, candidate, split):
    paired = compare(frozen, baseline, candidate, split)
    cutoffs = {t["k"] for t in json.loads(frozen) if t["split"] == split}
    if len(cutoffs) != 1:
        raise ValueError("use one retrieval cutoff per report")
    return {
        "schema_version": "aethyme-retrieval-monitor-v1",
        "split": split,
        "k": cutoffs.pop(),
        "metrics": {key: paired["all"][key] for key in METRICS},
    }


if __name__ == "__main__":
    split, freeze, left, right = sys.argv[1:]
    print(
        json.dumps(
            report(
                Path(freeze).read_bytes(),
                json.loads(Path(left).read_bytes()),
                json.loads(Path(right).read_bytes()),
                split,
            ),
            sort_keys=True,
            allow_nan=False,
        )
    )
