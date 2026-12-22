import copy

import pytest

from aethyme_eval.retrieval.release_pairs import APPROVED_MATRIX_SHA256, compare


@pytest.fixture
def inputs():
    thresholds = {
        "minimum_paired_samples_per_slice": 30,
        "task_success_lower_delta_pp_min": 0.0,
        "required_evidence_recall_lower_delta_pp_min": 0.0,
        "latency_ratio_stop": 2.0,
        "latency_ratio_warn": 1.5,
        "token_ratio_stop": 1.5,
        "token_ratio_warn": 1.25,
        "cost_ratio_stop": 1.75,
        "cost_ratio_warn": 1.25,
        "duration_ratio_stop": 2.0,
        "duration_ratio_warn": 1.5,
        "quality_tradeoff_points": 5.0,
        "resource_ceiling_ratio": 1.0,
    }
    groups = [
        {
            "group_id": f"g{i}",
            "stratum": f"s{i % 2}",
            "slices": ["all"],
            "recall_applicable": True,
        }
        for i in range(32)
    ]
    baseline = {
        "success": 1,
        "recall": 0.75,
        "latency_ms": 10,
        "tokens": 100,
        "cost": 1,
        "duration_ms": 100,
    }
    matrix = {"thresholds": thresholds}
    inventory = {
        "schema": "r9-pair-inventory/v1",
        "matrix_sha256": APPROVED_MATRIX_SHA256,
        "seed": 54,
        "slices": {"all": ["s0", "s1"]},
        "groups": groups,
        "resource_ceilings": dict.fromkeys(("cpu", "memory", "disk", "io"), 10),
    }
    pairs = {
        "schema": "r9-pair-observations/v1",
        "inventory_sha256": "fixture",
        "rows": [
            {
                "group_id": group["group_id"],
                "baseline": baseline.copy(),
                "candidate": baseline | {"recall": 1},
            }
            for group in groups
        ],
        "resource_peaks": dict.fromkeys(("cpu", "memory", "disk", "io"), 5),
    }
    return matrix, APPROVED_MATRIX_SHA256, inventory, "fixture", pairs


def test_reproducible_qualifying_diagnostic(inputs):
    report = compare(*inputs)
    assert report == compare(*inputs)
    assert report["status"] == "qualifies_diagnostics"
    assert report["slices"]["all"]["metrics"]["recall"]["ci95_delta_pp"] == [25, 25]
    assert report["promotion_authorized"] is False


def test_missing_inconclusive_and_latency_stop(inputs):
    changed = copy.deepcopy(inputs)
    changed[-1]["rows"].pop()
    report = compare(*changed)
    assert report["status"] == "inconclusive"
    assert report["slices"]["all"]["metrics"]["success"]["unknown"] == 1
    for row in inputs[-1]["rows"]:
        row["candidate"]["latency_ms"] = 30
    assert compare(*inputs)["status"] == "rejected"


def test_duplicate_and_undeclared_inventory_fail(inputs):
    changed = copy.deepcopy(inputs)
    changed[2]["groups"].append(changed[2]["groups"][0])
    with pytest.raises(ValueError, match="duplicate"):
        compare(*changed)
    inputs[2]["slices"]["all"].append("missing")
    with pytest.raises(ValueError, match="stratum"):
        compare(*inputs)
