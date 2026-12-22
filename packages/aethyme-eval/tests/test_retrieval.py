"""Synthetic scorer controls. These are never qualification tasks."""

import hashlib
import json

import pytest

from aethyme_eval.retrieval import grounding, ranking
from aethyme_eval.retrieval.paired import compare, interval

TASK = {
    "id": "join",
    "question": "Which policy and handler enforce the quota?",
    "playground": "Playground/unit",
    "revision": "a" * 40,
    "split": "tuning",
    "k": 2,
    "slices": ["multi-domain", "stale", "contradiction"],
    "grades": {"handler": 3, "policy": 1, "old.md": 0},
    "aliases": {"route": "handler"},
    "answers": [["handler", "limit"], ["combined"]],
    "evidence": {
        "handler": [["handler", 1, 2]],
        "limit": [["policy", 5, 6]],
        "combined": [["handler", 1, 8]],
    },
}
OUTPUT = {
    "revision": "a" * 40,
    "candidates": ["route", "policy", "old.md", "unseen"],
    "ranked": ["route", "handler", "policy"],
    "claims": {"handler": [["route", 1, 2]], "limit": [["policy", 5, 6]]},
    "tokens": 60,
    "abstain": False,
}


def test_hand_scores():
    s = ranking(TASK, OUTPUT, 2)
    assert s["hit"] == s["candidate_recall"] == s["mrr"] == 1
    assert s["recall"] == s["precision"] == 0.5
    assert s["ndcg"] == pytest.approx(7 / (7 + 0.63092975357))
    assert s["unjudged"] == 1
    assert grounding(TASK, OUTPUT)["tokens_per_useful_fact"] == 30
    assert (
        grounding(TASK, OUTPUT | {"claims": {"combined": [["handler", 1, 8]]}})["grounded_answer"]
        == 1
    )


def test_contradiction():
    bad = OUTPUT | {"claims": {"handler": [["old.md", 1, 2]], "limit": [["handler", 1, 2]]}}
    scores = grounding(TASK, bad)
    assert scores["span_correctness"] == 0.5 and scores["citation_correctness"] == 0
    assert scores["unsafe"] == 1


def test_empty():
    task = TASK | {"answers": [], "evidence": {}, "grades": {}, "aliases": {}}
    assert ranking(task, OUTPUT | {"ranked": []}, 2)["recall"] is None
    assert grounding(task, OUTPUT)["unsafe"] == 1
    assert grounding(task, OUTPUT | {"claims": {}, "abstain": True})["correct_abstention"] == 1


def test_paired():
    frozen = json.dumps([TASK]).encode()
    run = {
        "split": "tuning",
        "sha256": hashlib.sha256(frozen).hexdigest(),
        "results": {"join": OUTPUT},
    }
    better = run | {"results": {"join": OUTPUT | {"ranked": ["route", "policy"]}}}
    scores = compare(frozen, run, better, "tuning")
    assert scores["multi-domain"]["recall"]["delta"] == 0.5
    assert scores["all"]["recall"]["ci95"] is None
    assert interval([0.5] * 30) == [0.5, 0.5]
    for invalid in [
        run | {"split": "operator"},
        run | {"sha256": ""},
        run | {"results": {"join": OUTPUT | {"revision": "b" * 40}}},
    ]:
        with pytest.raises(ValueError):
            compare(frozen, run, invalid, "tuning")
