"""Synthetic presentation checks. Never use as release evidence."""

import hashlib
import json

import pytest
from test_retrieval import OUTPUT, TASK

from aethyme_eval.retrieval.monitor import report


def runs(tasks):
    frozen = json.dumps(tasks).encode()
    left = {
        "split": "tuning",
        "sha256": hashlib.sha256(frozen).hexdigest(),
        "results": {t["id"]: OUTPUT for t in tasks},
    }
    right = left | {"results": {t["id"]: OUTPUT | {"ranked": ["old.md"]} for t in tasks}}
    return frozen, left, right


def test_regression_and_privacy():
    output = report(*runs([TASK]), "tuning")
    assert output["k"] == 2
    for name in ("precision", "recall"):
        assert output["metrics"][name]["delta"] == -0.5
        assert output["metrics"][name]["ci95"] is None
    for text in ("handler", "old.md", "stale", TASK["question"], TASK["id"]):
        assert text not in json.dumps(output)


def test_cutoffs_cannot_mix():
    tasks = [TASK, TASK | {"id": "other", "question": "other", "k": 3}]
    with pytest.raises(ValueError, match="cutoff"):
        report(*runs(tasks), "tuning")
