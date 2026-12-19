import json

import pytest

from aethyme_eval.cli import main
from aethyme_eval.knowledge import compare, plan, replay


@pytest.fixture
def sample():
    model = plan(
        {"t01": ["title", "spec", "acceptance"]},
        ["first", "second"],
        {"clean": None, "installed": "a" * 64, "candidate": "b" * 64},
        "model",
        60,
        19,
    )
    for spec in model["trials"]:
        model["receipts"].append(
            {
                "observed_path": spec["cohort"]["path"],
                "id": spec["id"],
                "spec_sha256": spec["id"],
                "completed": True,
                "hidden": True,
                "suite": True,
                "blind_pass": True,
                "defects": 0,
                "provider_tokens": 42,
                "estimated_tokens": 51,
                "provider_micro_usd": 7,
                "wall_ms": 1000,
                "agent_ms": 500,
                "rework": 0,
                "coordination_turns": 1,
                "human_corrections": 0,
            }
        )
    return model


@pytest.mark.parametrize(
    "change",
    [
        {"provider_micro_usd": 1, "hidden": False},
        {"wall_ms": 100, "defects": 1},
        {"blind_pass": False},
    ],
)
def test_quality_before_efficiency(sample, change):
    index = next(i for i, row in enumerate(sample["trials"]) if row["arm"] == "candidate")
    sample["receipts"][index].update(change)
    assert compare(sample)["decision"] == "reject"


def test_replay_and_unknown_cost(sample, tmp_path, monkeypatch):
    manifest = tmp_path / "replay.json"
    monkeypatch.setenv("AETHYME_KNOWLEDGE_M1", "1")
    manifest.write_text(json.dumps(sample))
    assert main(["paired-replay", str(manifest)]) == 0
    assert replay(manifest) == replay(manifest)
    arm = compare(sample)["arms"]["candidate"]
    assert arm["successes"] == 6
    assert arm["micro_usd_per_success"]["estimate"] == 7
    assert arm["provider_tokens"]["total"] == 252
    assert arm["estimated_tokens"]["total"] == 306
    sample["receipts"][0].pop("provider_tokens")
    manifest.write_text(json.dumps(sample))
    assert main(["paired-replay", str(manifest)]) == 3
    assert replay(manifest) == replay(manifest)


def test_cohort_mismatch_and_missing_receipts(sample):
    sample["receipts"].pop()
    assert compare(sample)["missing"] == 1
    sample["trials"].pop()
    with pytest.raises(ValueError, match="unequal"):
        compare(sample)
