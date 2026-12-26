"""Reject malformed task output before it can launch work or affect a score."""

import json
import sys
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from aethyme_eval.runner.fixture import fill
from aethyme_eval.runner.model import Arm, Provider, SuiteError, Task
from aethyme_eval.runner.scoring import score_plan

TRIAL = {"task": "t", "arm": "a", "repetition": 1}
SEAT = {"slot": "s", "harness": "claude", "directory": "/work", "prompt": "go"}


@pytest.fixture
def suite(tmp_path):
    task = Task("t", slots={"s": "p"}, plan=("plan",), score=("score",),
                pass_equal=(("total", "done"),), pass_true=("green",))
    return SimpleNamespace(tasks={"t": task}, arms={"a": Arm("a")}, path=tmp_path / "suite.toml",
                           providers={"p": Provider("p", "claude")})


@pytest.mark.parametrize("slots", [
    None, [None], [SEAT, SEAT], [dict(SEAT, args="--flag")], [dict(SEAT, directory=None)],
    [dict(SEAT, moves="false")], [dict(SEAT, env={"TOKEN": 1})], [dict(SEAT, path_prepend=[2])],
])
def test_bad_plan_cannot_start_agents(tmp_path, suite, slots):
    data = {"repo": str(tmp_path), "slots": slots}
    (tmp_path / "launch_plan.json").write_text(json.dumps(data))
    with patch("aethyme_eval.runner.fixture.run_commands"), pytest.raises(SuiteError):
        fill(suite, TRIAL, tmp_path, tmp_path)


def test_plan_retains_extension_fields(tmp_path, suite):
    data = {"repo": str(tmp_path), "slots": [SEAT], "version": 17}
    (tmp_path / "launch_plan.json").write_text(json.dumps(data))
    with patch("aethyme_eval.runner.fixture.run_commands"):
        assert fill(suite, TRIAL, tmp_path, tmp_path)[1] == data


@pytest.mark.parametrize("headline,expected", [
    ({"done": None, "total": None, "green": True}, None),
    ({"done": True, "total": 1, "green": True}, None),
    ({"done": -1, "total": -1, "green": True}, None),
    ({"done": 1.0, "total": 1, "green": True}, None),
    ({"done": 1, "total": 2, "green": True}, False),
    (None, None), ([], None), ({"done": 1}, None),
    ({"done": 1, "total": 2, "green": "false"}, None),
    ({"done": 0, "total": 0}, None),
    ({"done": 0, "total": 0, "green": None}, False),
    ({"done": 0, "total": 0, "green": False}, False),
    ({"done": 1, "total": 1, "green": True}, True),
])
def test_score_validation_precedes_comparison(tmp_path, suite, headline, expected):
    output = tmp_path / "result.json"
    output.write_text(json.dumps({"headline": headline}))
    command = (sys.executable, "-c", "import os; os.replace('result.json', 'score.json')")
    suite.tasks["t"] = replace(suite.tasks["t"], score=command)
    attempt = {"slot": str(tmp_path), "directory": str(tmp_path), "check_passed": None,
               "started": 0, "ended": 1}
    score_plan(SimpleNamespace(suite=suite), TRIAL, attempt)
    assert attempt["check_passed"] is expected
    assert ("score_error" in attempt) == (expected is None)
    assert ("headline" in attempt) == (expected is not None)
