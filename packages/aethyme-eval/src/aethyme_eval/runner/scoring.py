"""The hidden check, run only after the agents are gone and away from their folders."""

from __future__ import annotations

import datetime as dt
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

from ..shared.proc import run_bounded
from .fixture import values_for
from .task_inputs import read_headline


def score_hidden(check: Path, result: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="eval-check-") as scratch:
        shutil.copyfile(check, Path(scratch) / "hidden.py")
        env = {
            # Candidate modules are imported by the check. Give them a clean
            # process environment, independent of the operator's login.
            "HOME": scratch,
            "TMPDIR": scratch,
            "PATH": os.defpath,
            "PYTHONPATH": str(result),
            "EVAL_WORKSPACE": str(result),
            "PYTHONDONTWRITEBYTECODE": "1",
        }
        run = run_bounded(
            [sys.executable, "-m", "unittest", "-q", "hidden"],
            cwd=scratch,
            env=env,
            timeout=300,
            capture_output=True,
            text=True,
        )
    return run.returncode == 0


def operator_log(attempt: dict) -> str:
    stamp = dt.datetime.fromtimestamp
    return "".join(
        json.dumps({"ts": stamp(attempt[key], dt.UTC).isoformat(), "kind": kind}) + "\n"
        for key, kind in (("started", "arm_start"), ("ended", "arm_end"))
        if key in attempt
    )


def score_plan(run, trial: dict, attempt: dict) -> None:
    """A plan task brings its own scorer, which writes `score.json` in the attempt directory."""
    suite, directory = run.suite, Path(attempt["directory"])
    task, arm = suite.tasks[trial["task"]], suite.arms[trial["arm"]]
    values = values_for(suite, arm, trial, Path(attempt["slot"]), directory)
    attempt.pop("score_error", None)
    attempt.pop("headline", None)
    attempt["check_passed"] = None
    stage = "operator log"
    try:
        (Path(attempt["slot"]) / "operator_log.jsonl").write_text(operator_log(attempt))
        for index, command in enumerate((*arm.after, task.score)):
            stage = "scorer" if index == len(arm.after) else f"after command {index + 1}"
            if not command:
                attempt["score_error"] = f"missing {stage} command"
                return
            if index == len(arm.after):
                # A previous invocation or an after-command may have left output behind.
                (directory / "score.json").unlink(missing_ok=True)
            argv = [part.format(**values) for part in command]
            result = run_bounded(argv, cwd=suite.path.parent, timeout=600, capture_output=True)
            if result.returncode:
                attempt["score_error"] = f"{stage} exited with status {result.returncode}"
                return
    except (OSError, KeyError, ValueError, IndexError) as error:
        attempt["score_error"] = f"{stage} failed ({type(error).__name__})"
        return
    try:
        head = read_headline(directory, task)
    except ValueError:
        attempt["score_error"] = "the scorer wrote an invalid score.json"
        return
    except OSError:
        attempt["score_error"] = "the scorer wrote no score.json"
        return
    attempt["headline"] = head
    attempt["check_passed"] = all(head[a] == head[b] for a, b in task.pass_equal) and all(
        head[k] is True for k in task.pass_true
    )


def score_all(run) -> None:
    """Turn every `done` attempt into `completed` or `failed_task`; record partial work too."""
    for trial in run.state["trials"]:
        task = run.suite.tasks[trial["task"]]
        for attempt in trial["attempts"]:
            result = Path(attempt["directory"]) / "result"
            if attempt["check_passed"] is None and task.check and result.is_dir():
                attempt["check_passed"] = score_hidden(task.check, result)
            if attempt["outcome"] == "done":
                passed = attempt["check_passed"]
                attempt["outcome"] = {True: "completed", False: "failed_task"}.get(
                    passed, "infrastructure_error" if task.check or task.plan else "completed"
                )
                if trial["attempts"][-1] is attempt:
                    trial["outcome"] = attempt["outcome"]
