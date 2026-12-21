"""Executable example of an offline paired utility experiment."""

import hashlib
import json
import subprocess
import sys

import pytest

from aethyme_eval.retrieval.evidence_trials import ARMS, compare


def fixture(count=4):
    tasks = [
        {
            "id": f"private-task-{index}",
            "seed": 42,
            "revision": "a" * 40,
            "budget": 1000,
            "verifier": "private-verifier-v1",
            "independent_group": f"private-group-{index}",
            "historical": index % 2 == 0,
            "negative": index % 2 == 1,
        }
        for index in range(count)
    ]
    frozen = json.dumps(tasks).encode()
    runs = {
        arm: {
            "sha256": hashlib.sha256(frozen).hexdigest(),
            "results": {
                task["id"]: {
                    **{key: task[key] for key in ("seed", "revision", "budget", "verifier")},
                    "verdict": "passed" if index % 2 == 0 else "failed",
                    "tokens": 100 if arm == "off" else 140,
                    "latency_ms": 200 if arm == "off" else 250,
                    "answer": "private answer",
                }
                for index, task in enumerate(tasks)
            },
        }
        for arm in ARMS
    }
    return frozen, runs


def test_paired_utility_cli(tmp_path):
    frozen, runs = fixture()
    links = runs["links"]["results"]
    links["private-task-0"]["verdict"] = "failed"
    links["private-task-1"]["verdict"] = "passed"
    links["private-task-2"]["verdict"] = "unknown"
    del links["private-task-3"]
    frozen_path = tmp_path / "frozen.json"
    frozen_path.write_bytes(frozen)
    trial_path = tmp_path / "trials.json"
    trial_path.write_text(json.dumps(runs))
    result = subprocess.run(
        [
            sys.executable,
            "-B",
            "-m",
            "aethyme_eval.retrieval.evidence_trials",
            str(frozen_path),
            str(trial_path),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    assert "private" not in result.stdout
    report = json.loads(result.stdout)
    assert set(report["comparisons"]) == set(ARMS) - {"off"}
    pair = report["comparisons"]["links"]["all"]
    assert pair["observed"] == {"off": 4, "candidate": 3}
    assert pair["known_pairs"] == pair["unknown_pairs"] == 2
    assert pair["coverage"] == 0.5
    assert pair["transitions"]["passed_to_failed"] == 1
    assert pair["transitions"]["failed_to_passed"] == 1
    assert pair["transitions"]["passed_to_unknown"] == 1
    assert pair["transitions"]["failed_to_unknown"] == 1
    assert pair["success_rate"]["delta"] == 0
    assert pair["success_rate"]["ci95"] is None
    assert pair["tokens_per_verified_success"] == {
        "known_pairs": 2,
        "off": 200,
        "candidate": 280,
    }
    assert pair["mean_latency_ms"] == {
        "known_pairs": 3,
        "off": 200,
        "candidate": 250,
        "delta": 50,
    }
    assert report["comparisons"]["links"]["historical"]["success_rate"]["delta"] == -1
    assert report["comparisons"]["links"]["negative"]["success_rate"]["delta"] == 1


@pytest.mark.parametrize(
    "pin,value",
    [
        ("seed", True),
        ("revision", "b" * 40),
        ("budget", 500),
        ("verifier", "other"),
        ("verdict", "success"),
        ("tokens", -1),
        ("latency_ms", float("nan")),
    ],
)
def test_mismatched_pin_or_invalid_measurement(pin, value):
    frozen, runs = fixture()
    runs["history"]["results"]["private-task-0"][pin] = value
    with pytest.raises(ValueError):
        compare(frozen, runs)


@pytest.mark.parametrize(
    "count,distinct,has_interval",
    [
        (29, True, False),
        (30, True, True),
        (30, False, False),
    ],
)
def test_confidence_requires_independent_known_pairs(count, distinct, has_interval):
    frozen, runs = fixture(count)
    tasks = json.loads(frozen)
    if not distinct:
        tasks[0]["independent_group"] = tasks[1]["independent_group"]
        frozen = json.dumps(tasks).encode()
        for run in runs.values():
            run["sha256"] = hashlib.sha256(frozen).hexdigest()
    result = compare(frozen, runs)["comparisons"]["brief"]["all"]["success_rate"]
    assert (result["ci95"] is not None) == has_interval
    if has_interval:
        assert result["ci95"] == [0, 0]


def test_empty_slice_zero_success_and_incomplete_costs():
    frozen, runs = fixture(1)
    runs["off"]["results"]["private-task-0"]["verdict"] = "failed"
    runs["graph"]["results"]["private-task-0"]["verdict"] = "failed"
    del runs["graph"]["results"]["private-task-0"]["latency_ms"]
    report = compare(frozen, runs)["comparisons"]["graph"]
    assert report["negative"]["tasks"] == 0
    assert report["negative"]["coverage"] is None
    assert report["negative"]["success_rate"]["delta"] is None
    assert report["all"]["tokens_per_verified_success"]["off"] is None
    assert report["all"]["tokens_per_verified_success"]["candidate"] is None
    assert report["all"]["mean_latency_ms"]["known_pairs"] == 0
