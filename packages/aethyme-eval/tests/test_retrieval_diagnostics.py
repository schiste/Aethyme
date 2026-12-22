import hashlib
import json

import pytest
from test_retrieval_monitor_rank import collector_arms

from aethyme_eval.retrieval.diagnostics import diagnose


def test_visible_slots_differ_from_distinct_sources():
    frozen, left, right = collector_arms(2)
    result = diagnose(frozen, left, right, hashlib.sha256(frozen).hexdigest())
    metrics = result["metrics"]
    assert metrics["first_relevant"]["increased"] == 2
    assert metrics["visible_path_precision"]["candidate"] == 0.5
    assert metrics["distinct_path_precision"]["candidate"] == 1
    assert metrics["repeated_path_slots"]["candidate"] == 1
    assert metrics["unfilled_slots"]["baseline"] == 1
    assert metrics["partial"]["decreased"] == 2
    assert "handler" not in json.dumps(result)


def test_unknown_is_not_a_miss_and_ceiling_counts_only_judgments():
    frozen, left, right = collector_arms(1)
    tasks = json.loads(frozen)
    tasks[0]["grades"]["policy"] = 0
    frozen = json.dumps(tasks).encode()
    left["results"]["task-0"].update(ranked=["unknown"], citations=[{"path": "unknown"}])
    result = diagnose(frozen, left, right, hashlib.sha256(frozen).hexdigest())
    assert result["judged_precision_ceiling"] == 0.5
    assert result["metrics"]["first_relevant"]["unknown"] == 1
    assert result["metrics"]["first_relevant"]["decreased"] == 0


def test_rejects_bad_pin_and_swapped_builds():
    frozen, left, right = collector_arms(1)
    with pytest.raises(ValueError, match="frozen"):
        diagnose(frozen, left, right, "0" * 64)
    with pytest.raises(ValueError, match="distinct"):
        diagnose(frozen, left, left, hashlib.sha256(frozen).hexdigest())
