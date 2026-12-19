"""Synthetic mismatch seeds, never counted as independent reviews."""

import hashlib
import json

import pytest

from aethyme_eval.maintenance import STAGES, evaluate
from aethyme_eval.maintenance.__main__ import replay


def example():
    events = []
    predictions = {}
    for step, stage in enumerate(STAGES):
        labels = {s: s not in ("block", "update") for s in STAGES}
        events.append(
            {
                "id": stage,
                "actor": step % 2,
                "step": step,
                "labels": labels,
                "intent": "change API",
                "scope": "historical",
                "visibility": "team",
                "relationship": "same contract",
                "decision": "policy v1",
                "stale_context": ["policy v0"],
                "resource_class": "docs",
                "edit_policy": "noop",
                "reviewer_correction": stage == "classification",
            }
        )
        predictions[stage] = {
            "stages": labels | {stage: not labels[stage]},
            "used_context": ["policy v0" if stage == "retrieval" else "policy v1"],
        }
    return events, predictions


def test_independent_seeds():
    events, predictions = example()
    predictions["classification"]["stages"]["retrieval"] = False
    report = evaluate(events, predictions)
    assert report["first_error"] == dict.fromkeys(STAGES, 1)
    assert report["classes"]["retrieval"]["docs"]["fn"] == 2
    assert report["false_blocks"] == report["redundant_edit_rate"] == 1
    assert report["durable_recall"] == 6 / 7
    assert report["reviewer_correction_rate"] == report["stale_context_rate"] == 1 / 7
    assert report["stages"]["collision"]["f1"] == 12 / 13


def test_missing_and_unjudged():
    events, predictions = example()
    del predictions["classification"]
    events[1]["labels"]["collision"] = None
    events[2]["labels"]["block"] = True
    events[5]["edit_policy"] = "forbidden"
    r = evaluate(events, predictions)
    assert r["counts"]["unjudged"] == r["counts"]["unresolved"] == 1
    assert r["missed_violations"] == r["counts"]["forbidden"] == 1
    assert r["coverage"] == 5 / 7
    assert r["stages"]["collision"]["unknown"] == 2
    assert r["redundant_edit_rate"] == 0


def test_replay_boundary():
    events, predictions = example()
    case = {
        "timeline": events,
        "playground": "Playground/unit",
        "revision": "a" * 40,
        "diff": "diff --git a/api b/api\n-old\n+new",
        "independent_review": True,
    }
    frozen = json.dumps(case).encode()
    run = {
        "sha256": hashlib.sha256(frozen).hexdigest(),
        "kind": "labelled",
        "predictions": predictions,
    }
    assert replay(frozen, run)["coverage"] == 1
    for invalid in [run | {"kind": "live"}, run | {"sha256": "wrong"}]:
        with pytest.raises(ValueError):
            replay(frozen, invalid)
    case["independent_review"] = False
    frozen = json.dumps(case).encode()
    with pytest.raises(ValueError):
        replay(frozen, run | {"sha256": hashlib.sha256(frozen).hexdigest()})
