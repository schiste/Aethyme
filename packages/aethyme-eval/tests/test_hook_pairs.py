import json

import pytest

from aethyme_eval.retrieval.hook_pairs import audit


def sample(i):
    return [
        {
            "pair": i,
            "arm": a,
            "phase": p,
            "wall": 100 + i if a == "old" else 80 + i,
            "rss": 1,
            "duration": 60,
            "cpu": 20,
            "graph": 5,
            "broker": 25,
            "prompt": "private",
            "profiling": {"expected": 4, "observed": 4, "open": 0, "terminal": "success"},
            "mode": "replace" if p == "changed" else "unchanged",
            "included": 3 if p == "changed" else 0,
            "delivery": "context" if p == "changed" else "silent",
            "output": 130 if p == "changed" else 0,
        }
        for p in ("changed", "repeat")
        for a in ("old", "new")
    ]


def test_percentiles_and_pair_delta():
    stats = audit([row for n in range(40) for row in sample(n)], 40)
    assert stats["complete"] == 40
    assert stats["metrics"]["changed"]["old"]["wall"]["p95"] == 137
    assert stats["metrics"]["repeat"]["paired_wall_delta"]["median"] == -20
    assert "private" not in json.dumps(stats)


@pytest.mark.parametrize(
    "patch",
    [
        {"wall": float("nan")},
        {"mode": "unchanged"},
        {"output": 0},
        {"delivery": "silent"},
        {"profiling": {}},
        {"included": 0},
        {"arm": "new"},
    ],
)
def test_bad_delivery_excludes_whole_pair_and_counts_missing(patch):
    items = sample(0)
    items[0].update(patch)
    result = audit(items + sample(1), 3)
    assert result["excluded"] == 2
    assert result["metrics"]["changed"]["old"]["wall"]["p95"] is None
    assert result["metrics"]["repeat"]["new"]["wall"]["median"] == 81


def test_duplicate_or_missing_arm_fails_closed():
    rows = sample(0)
    assert audit(rows[:-1], 1)["complete"] == 0
    assert audit(rows + rows[:1], 1)["complete"] == 0
    with pytest.raises(ValueError):
        audit(sample(9), 1)
