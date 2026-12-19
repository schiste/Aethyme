"""Synthetic report boundaries. No Playground claims."""

import json

import pytest

from aethyme_eval.improve import evaluator, execute
from aethyme_eval.improve.cycle import cycle


def fixture(delta=0.1):
    common = {
        "criteria": evaluator(),
        "independent": "f" * 64,
        "workload": "a" * 64,
        "candidate": "b" * 64,
    }
    plan = common | {
        "hypothesis": "private thought",
        "subsystem": "private name",
        "primary": "recall",
        "minimum_gain": 0.01,
        "budget": 10,
        "max_ms": 100,
    }
    receipt = common | {"cost": 2, "duration_ms": 10}
    report = {
        "sentinel": {
            "schema_version": "aethyme-eval-comparison-v1",
            "rows": [{"status": "pass"}],
            "summary": {
                "total": 1,
                "fail": 0,
                "warn": 0,
                "missing_baseline": 0,
                "environment_drift": 0,
            },
        },
        "retrieval": {
            "all": {
                "recall": {
                    "baseline": 0.5,
                    "delta": delta,
                    "n": 30,
                    "unknown": 0,
                    "ci95": [delta - 0.02, delta + 0.02],
                }
            }
        },
        "maintenance": {"events": 2, "coverage": 1, "false_blocks": 0, "missed_violations": 0},
        "profile": {
            "samples": 1,
            "source": "simulation",
            "qualified": False,
            "rows": [{"coverage": 1, "warning": False}],
        },
        "agent": {"decision": "accept"},
    }
    metrics = report["retrieval"]["all"]
    metrics["precision"] = metrics["recall"] | {"delta": 0.0, "ci95": [0.0, 0.0]}
    metrics["unsafe"] = metrics["precision"] | {"baseline": 0.0}
    repeat = report | {
        "sentinel": report["sentinel"] | {"rows": [{"status": "pass", "cost_ratio": 0.96}]}
    }
    return {
        "plan": plan,
        "baseline": receipt | {"baseline": 0.5},
        "run": receipt | {"report": report},
        "verify": receipt | {"report": repeat},
    }


@pytest.mark.parametrize(
    ("delta", "expected"), [(0.1, "improved"), (-0.2, "regressed"), (0, "inconclusive")]
)
def test_cycle(tmp_path, delta, expected):
    path = tmp_path / "local.db"
    report = cycle(path, fixture(delta))
    assert report["decision"] == expected == report["verification"]
    assert report["physical_unknown"] and not report["verified_gain"]
    assert report["cost"] == 6
    assert "private" not in json.dumps(execute(path, "history", {}))


def test_resume(tmp_path):
    path = tmp_path / "local.db"
    f = fixture()
    plan = execute(path, "plan", f["plan"])
    assert execute(path, "plan", f["plan"])["duplicate_rejected"]
    key = {"id": plan["id"], "pin": plan["pin"]}
    execute(path, "baseline", key | f["baseline"])
    execute(path, "pause", key)
    with pytest.raises(ValueError):
        execute(path, "run", key | f["run"])
    assert execute(path, "resume", key)["stage"] == "baseline"
    for wrong in [
        {"independent": "1" * 64},
        {"pin": "wrong"},
        {"cost": 999},
        {"candidate": "2" * 64},
    ]:
        with pytest.raises(ValueError):
            execute(path, "run", key | f["run"] | wrong)
    execute(path, "run", key | f["run"])
    execute(path, "compare", key)
    with pytest.raises(ValueError):
        execute(path, "verify", key | f["run"])
    assert execute(path, "verify", key | f["verify"])["duplicates"] == 1
    assert execute(path, "revert", key | {"reason": "manual"})["stage"] == "reverted"


def test_guardrails(tmp_path):
    f = fixture()
    f["run"]["report"]["agent"]["decision"] = "reject"
    assert cycle(tmp_path / "local.db", f)["decision"] == "regressed"
    sentinel = f["run"]["report"]["sentinel"]
    sentinel["rows"] = [{"key": "private", "status": "fail", "current_n": 30, "cost_ratio": 2}]
    assert execute(None, "observe", sentinel) == [
        {"severity": "fail", "samples": 30, "worst_ratio": 2, "row": 0}
    ]


def test_baseline_requires_planned_candidate(tmp_path):
    path = tmp_path / "ledger.db"
    f = fixture()
    f["baseline"]["candidate"] = "9" * 64
    with pytest.raises(ValueError, match="candidate drift"):
        cycle(path, f)
    (row,) = execute(path, "history", {})
    assert row["stage"] == "planned" and row["cost"] == 0


@pytest.mark.parametrize("unknown", [None, ["cpu_ms"], []])
def test_verification_requires_explicit_complete_measurements(tmp_path, unknown):
    f = fixture()
    profile = f["run"]["report"]["profile"]
    profile.update(source="physical", qualified=True)
    if unknown is not None:
        profile["unknown_physical_metrics"] = unknown
    result = cycle(tmp_path / "ledger.db", f)
    assert result["verified_gain"] is (unknown == [])


def test_different_metadata_cannot_replay_same_observation(tmp_path):
    f = fixture()
    f["verify"]["report"] = f["run"]["report"] | {"repeat": 99}
    with pytest.raises(ValueError, match="replayed evidence"):
        cycle(tmp_path / "ledger.db", f)
