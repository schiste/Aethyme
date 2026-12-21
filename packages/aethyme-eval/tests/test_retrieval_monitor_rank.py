"""Synthetic rank-only monitor checks. These are never qualification tasks."""

import hashlib
import json

import pytest
from test_retrieval import TASK

from aethyme_eval.retrieval.monitor import report


def collector_arms(n):
    tasks = [
        TASK
        | {
            "id": f"task-{i}",
            "question": f"Where is quota {i}?",
            "split": "heldout",
            "knowledge_revision": "b" * 64,
        }
        for i in range(n)
    ]
    manifest = {
        "schema_version": 1,
        "git_head": TASK["revision"],
        "revision": "b" * 64,
        "tasks": [{"id": t["id"], "question": t["question"]} for t in tasks],
    }
    digest = hashlib.sha256(
        json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    left = {
        "schema_version": 1,
        "git_head": manifest["git_head"],
        "revision": manifest["revision"],
        "split": "heldout",
        "manifest_sha256": digest,
        "binary_sha256": "c" * 64,
        "results": {
            t["id"]: {
                "status": "partial",
                "revision": manifest["revision"],
                "ranked": ["old.md"],
                "citations": [{"path": "old.md"}],
            }
            for t in tasks
        },
    }
    right = left | {
        "binary_sha256": "d" * 64,
        "results": {
            key: row
            | {
                "status": "ok",
                "ranked": ["handler", "policy"],
                "citations": [{"path": "handler"}, {"path": "handler"}, {"path": "policy"}],
            }
            for key, row in left["results"].items()
        },
    }
    return json.dumps(tasks).encode(), left, right


@pytest.mark.parametrize("n", [1, 30])
def test_rank_only_preserves_coverage_and_unknown_outcomes(n):
    output = report(*collector_arms(n), "heldout", rank_only=True)
    assert output["schema_version"] == "aethyme-retrieval-monitor-v1"
    assert output["scope"] == "returned_paths"
    metrics = output["metrics"]
    for key in ("precision", "recall", "ndcg"):
        assert metrics[key]["n"] == n
        assert metrics[key]["unknown"] == 0
        assert metrics[key]["delta"] == 1.0
        assert metrics[key]["ci95"] == ([1.0, 1.0] if n == 30 else None)
    for key in ("candidate_recall", "grounded_answer", "unsafe"):
        assert metrics[key] == {
            "n": 0,
            "unknown": n,
            "coverage": 0.0,
            "baseline": None,
            "candidate": None,
            "delta": None,
            "ci95": None,
        }
    for text in ("handler", "old.md", "quota", "task-0", "manifest_sha256", "binary_sha256"):
        assert text not in json.dumps(output)


def test_rank_only_rejects_mismatched_collection_pins():
    frozen, left, right = collector_arms(1)
    for invalid in [
        right | {"manifest_sha256": "wrong"},
        right | {"git_head": "wrong"},
        right | {"revision": "wrong"},
        right | {"binary_sha256": left["binary_sha256"]},
        right | {"results": {}},
    ]:
        with pytest.raises(ValueError):
            report(frozen, left, invalid, "heldout", rank_only=True)
    with pytest.raises(ValueError, match="heldout"):
        report(frozen, left, right, "tuning", rank_only=True)
