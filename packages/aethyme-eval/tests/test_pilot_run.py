"""Reproducible six-task fixture and failure admission checks."""

import json

import pytest

from aethyme_eval.retrieval.evidence_trials import ARMS, compare
from aethyme_eval.retrieval.pilot import run
from aethyme_eval.retrieval.pilot_config import arm_order, digest
from aethyme_eval.retrieval.pilot_fixture import generate


def test_reproducible_thirty_attempt_fixture(tmp_path):
    inputs = generate(tmp_path / "example")
    report = run(*inputs)
    assert report["stop_reason"] is None
    assert len(report["admitted_order"]) == 30
    assert report["planned_order"] == report["admitted_order"]
    for task_index, task in enumerate(json.loads(inputs[1])):
        block = report["admitted_order"][task_index * 5 : (task_index + 1) * 5]
        assert [arm for _, arm in block] == list(arm_order(task_index))
        assert {arm for _, arm in block} == set(ARMS)
        assert {task_id for task_id, _ in block} == {task["id"]}
    assert {arm for _, arm in report["admitted_order"][0:25:5]} == set(ARMS)
    outcomes = report["brief_vs_links"]["all"]
    assert outcomes["known_pairs"] == 5
    assert outcomes["transitions"]["failed_to_passed"] == 1
    assert outcomes["transitions"]["passed_to_failed"] == 1
    assert outcomes["transitions"]["passed_to_unknown"] == 1
    assert report["runs"]["brief"]["results"]["missing"]["reason"] == "adapter_failed"
    assert report["comparison"] == compare(inputs[1], report["runs"])
    assert report["accounting"]["known_tokens"] == 300
    assert report["accounting"]["known_usage"] == {
        "uncached_input": 150,
        "cached_input": 60,
        "output": 90,
    }
    assert report["accounting"]["total_usage_complete"]
    # Generate again independently; frozen bytes and known paired outcomes reproduce.
    second = generate(tmp_path / "another")
    assert second[0] == inputs[0] and second[1] == inputs[1]
    result = run(*second)
    assert (
        result["comparison"]["comparisons"]["brief"]["all"]["transitions"]
        == (report["comparison"]["comparisons"]["brief"]["all"]["transitions"])
    )
    assert result["accounting"] == report["accounting"]


def test_synthetic_mode_rejects_arbitrary_adapter_and_tariff(tmp_path):
    config, frozen, snapshot, agent, verifier, scratch = generate(tmp_path / "example")
    agent.write_text("raise SystemExit(1)")
    with pytest.raises(ValueError, match="bundled adapters"):
        run(
            config | {"agent_sha256": digest(agent.read_bytes())},
            frozen,
            snapshot,
            agent,
            verifier,
            scratch,
        )
    with pytest.raises(ValueError, match="explicit modeled budget"):
        run(
            config | {"adapter_mode": "trusted_offline"}, frozen, snapshot, agent, verifier, scratch
        )


def test_typed_pins_and_accounting_failure_stop(tmp_path):
    config, frozen, snapshot, agent, verifier, scratch = generate(tmp_path / "example")
    agent.write_bytes(
        agent.read_bytes().replace(b"json.dump({", b'pins["seed"] = True\njson.dump({')
    )
    tasks = json.loads(frozen)
    for task in tasks:
        task["nanousd_per_token"]["output"] = 1
    frozen = json.dumps(tasks).encode()
    config.update(
        adapter_mode="trusted_offline",
        max_nanousd=300,
        agent_sha256=digest(agent.read_bytes()),
        freeze_sha256=digest(frozen),
    )
    report = run(config, frozen, snapshot, agent, verifier, scratch)
    assert report["stop_reason"] == "unknown_usage"
    assert report["runs"]["off"]["results"]["gain"]["reason"] == "invalid_agent_accounting"
    assert report["accounting"]["attempts_with_unknown_usage"] == 1
    assert report["accounting"]["not_admitted"] == 29
    assert not report["accounting"]["total_usage_complete"]
