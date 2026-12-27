"""Accounting at exact admission limits and across incomplete subagent logs."""

import json

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.runner.collect import usage_of
from aethyme_eval.runner.fake_logs import claude_records
from aethyme_eval.runner.limits import tokens_used


@pytest.mark.parametrize(
    "cap, repetitions, finished, halted",
    [(115, 2, 1, "token_limit"), (116, 2, 1, "token_limit"), (116, 1, 1, None),
     (117, 2, 2, "token_limit")],
)
def test_admission_at_token_cap(tmp_path, monkeypatch, cap, repetitions, finished, halted):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = f"max_trials = 2\nmax_agents = 1\nmax_tokens = {cap}\nmax_wall_seconds = 60"
    suite = write_suite(tmp_path, limits=limits)
    suite.write_text(suite.read_text().replace("[suite]", f"[suite]\nrepetitions = {repetitions}"))
    code, report, state = run_suite(tmp_path, suite)
    assert code == (3 if halted else 0)
    assert report["halted"] == halted
    assert sum(len(t["attempts"]) for t in state["trials"]) == finished
    assert tokens_used(state) == (116 * finished, False)
    if cap == 116:
        assert state["trials"][0]["outcome"] == "completed"


@pytest.mark.parametrize(
    "child, expected, known",
    [("no_tokens", None, 116), ("success", 232, 232), ("no_model", 116, 116)],
)
def test_unmeasured_subagent_keeps_known_subtotal(tmp_path, child, expected, known):
    logs = [tmp_path / "primary", tmp_path / "child"]
    for path, kind in zip(logs, ("success", child), strict=True):
        records = claude_records({"prompt": "test"}, kind)
        if kind == "no_model":
            records = records[:1]
        path.write_text("".join(json.dumps(row) + "\n" for row in records))
    usage = usage_of(logs)
    assert usage["total"] == expected
    agent = {"usage": usage, "outcome": "done"}
    state = {"trials": [{"attempts": [{"agents": [agent]}]}]}
    assert tokens_used(state) == (known, expected is None)
    agent["outcome"] = "infrastructure_error"
    assert tokens_used(state) == (known, expected is None)


def test_codex_subagent_without_token_record_is_unknown(tmp_path):
    primary, child = tmp_path / "primary", tmp_path / "child"
    primary.write_text(json.dumps(claude_records({"prompt": ""}, "success")[1]))
    child.write_text(json.dumps({"type": "event_msg", "payload": {"type": "task_complete"}}))
    assert usage_of([primary, child])["total"] is None
