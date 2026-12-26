"""The scheduler decides on retries with the scorer outcome in hand."""

import sys
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from aethyme_eval.runner.finish import finish
from aethyme_eval.runner.model import Arm, Task
from aethyme_eval.runner.scoring import score_all

WRITE = """from pathlib import Path
Path('score.json').write_text('{{"headline": {{"green": true}}}}')
"""


def end(tmp_path, trial, script, after=()):
    task = Task("t", plan=("plan",), score=(sys.executable, "-c", script), pass_true=("green",))
    suite = SimpleNamespace(tasks={"t": task}, arms={"a": Arm("a", after=after)}, path=tmp_path / "s")
    run = SimpleNamespace(suite=suite, state={"trials": [trial]}, services={}, backend=None)
    agent = {"outcome": "done", "repo": str(tmp_path)}
    trial["attempts"].append(dict(slot=str(tmp_path), directory=str(tmp_path), agents=[agent],
                                  launched=True, outcome=None, check_passed=None))
    trial["status"] = "running"
    with patch("aethyme_eval.runner.finish.collect"):
        finish(run, trial)
    score_all(run)
    return trial["attempts"][-1]


@pytest.mark.parametrize("reason", ["missing", "exit", "timeout", "after", "malformed", "spawn"])
def test_failed_measurements_retry_once(tmp_path, reason):
    trial = dict(task="t", arm="a", id="t.a", repetition=1, attempts=[])
    (tmp_path / "score.json").write_text('{"headline": {"green": true}}')
    script = {
        "missing": "pass",
        "exit": WRITE + "raise SystemExit(7)",
        "timeout": WRITE + "raise SystemExit(124)",
        "malformed": "open('score.json','w').write('bad')",
    }.get(reason, WRITE)
    after = {"after": ((sys.executable, "-c", "raise SystemExit(3)"),),
             "spawn": (("missing-after-command",),)}.get(reason, ())
    failed = end(tmp_path, trial, script, after)
    assert failed["outcome"] == "infrastructure_error"
    assert failed["score_error"] and failed["check_passed"] is None
    assert trial["status"] == "pending"
    end(tmp_path, trial, WRITE)
    assert trial["status"] == "done" and trial["outcome"] == "completed"


def test_invalid_second_attempt_stops_and_task_failure_never_retries(tmp_path):
    trial = dict(task="t", arm="a", id="t.a", repetition=1, attempts=[])
    for _ in range(2):
        end(tmp_path, trial, "pass")
    assert trial["status"] == "done" and trial["outcome"] == "infrastructure_error"
    trial["attempts"] = []
    end(tmp_path, trial, WRITE.replace("true", "false"))
    assert trial["status"] == "done" and trial["outcome"] == "failed_task"
