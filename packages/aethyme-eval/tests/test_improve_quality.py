"""A better primary metric alone cannot establish a gain."""

import json

import pytest
from test_improve import fixture

from aethyme_eval.improve import execute
from aethyme_eval.improve.cycle import cycle


@pytest.mark.parametrize(
    ("name", "delta", "expected"),
    [
        ("precision", -0.1, "regressed"),
        ("unsafe", 0.05, "regressed"),
        ("precision", 0, "inconclusive"),
    ],
)
def test_quality_guardrails(tmp_path, name, delta, expected):
    bundle = fixture()
    metric = bundle["run"]["report"]["retrieval"]["all"][name]
    metric.update(delta=delta, ci95=[delta - 0.02, delta + 0.02])
    result = cycle(tmp_path / "ledger.db", bundle)
    assert result["decision"] == result["verification"] == expected
    assert result["quality"][name]["delta"] == delta
    assert result["quality"][name]["ci95"] == metric["ci95"]


@pytest.mark.parametrize("kind", ["missing", "sparse", "unknown", "invalid"])
def test_quality_absences(tmp_path, kind):
    bundle = fixture()
    metrics = bundle["run"]["report"]["retrieval"]["all"]
    if kind == "missing":
        del metrics["precision"]
    elif kind == "sparse":
        metrics["precision"].update(n=2, ci95=None)
    elif kind == "invalid":
        metrics["precision"].update(ci95=[False, True])
    else:
        metrics["precision"].update(unknown=1)
    result = cycle(tmp_path / "ledger.db", bundle)
    assert result["decision"] == "inconclusive" and result["guardrails_unknown"]
    if kind in ("missing", "invalid"):
        assert result["quality"]["precision"] is None


def test_private_slice_regression(tmp_path):
    path = tmp_path / "ledger.db"
    bundle = fixture()
    metrics = bundle["run"]["report"]["retrieval"]
    metrics["private label"] = {
        "recall": metrics["all"]["recall"] | {"delta": -0.2, "ci95": [-0.31, -0.09]}
    }
    assert cycle(path, bundle)["decision"] == "regressed"
    history = execute(path, "history", {})
    assert history[0]["regressed_slices"] == 1
    assert "private" not in json.dumps(history)


def test_independent_verification_loss(tmp_path):
    bundle = fixture()
    run = bundle["run"]["report"]
    run["profile"].update(source="physical", qualified=True, unknown_physical_metrics=[])
    metrics = run["retrieval"]["all"]
    bundle["verify"]["report"]["retrieval"] = {
        "all": metrics | {"unsafe": metrics["unsafe"] | {"delta": 0.05, "ci95": [0.02, 0.08]}}
    }
    result = cycle(tmp_path / "ledger.db", bundle)
    assert result["decision"] == "improved" and result["verification"] == "regressed"
    assert result["verification_quality"]["unsafe"]["delta"] == 0.05
    assert not result["verified_gain"]


def test_unknown_slice_does_not_inherit_aggregate_success(tmp_path):
    bundle = fixture()
    metrics = bundle["run"]["report"]["retrieval"]
    metrics["narrow"] = metrics["all"] | {"unsafe": metrics["all"]["unsafe"] | {"n": 29}}
    assert cycle(tmp_path / "ledger.db", bundle)["decision"] == "inconclusive"
