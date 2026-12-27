"""Read the parts of task-generated files that the runner consumes."""

from __future__ import annotations

import json
from pathlib import Path

from .model import SuiteError, Task


def read_object(path: Path) -> dict:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"{path.name} must contain an object")
    return data


def valid_seat(seat: object) -> bool:
    if not isinstance(seat, dict):
        return False
    for key in ("slot", "directory", "harness", "prompt"):
        value = seat.get(key)
        if not isinstance(value, str) or not value.strip() or "\0" in value:
            return False
    for key in ("args", "path_prepend"):
        items = seat.get(key, [])
        if not isinstance(items, list) or not all(isinstance(s, str) and "\0" not in s for s in items):
            return False
    env = seat.get("env", {})
    return (
        isinstance(seat.get("moves", False), bool)
        and isinstance(env, dict)
        and all(key and "=" not in key and "\0" not in key and isinstance(value, str)
                and "\0" not in value for key, value in env.items())
    )


def read_plan(slot: Path, task: Task) -> dict:
    try:
        plan = read_object(slot / "launch_plan.json")
    except (OSError, ValueError) as error:
        raise SuiteError(f"task {task.name}: cannot read launch_plan.json") from error
    repo, seats = plan.get("repo"), plan.get("slots")
    if not isinstance(repo, str) or not repo.strip() or "\0" in repo:
        raise SuiteError(f"task {task.name}: invalid plan repository")
    if not isinstance(seats, list) or not seats or not all(map(valid_seat, seats)):
        raise SuiteError(f"task {task.name}: invalid plan slots")
    if len(seats) != len(task.slots) or {s["slot"] for s in seats} != set(task.slots):
        raise SuiteError(f"task {task.name}: the plan's slots do not match the suite's")
    return plan


def read_headline(directory: Path, task: Task) -> dict:
    headline = read_object(directory / "score.json").get("headline")
    required = {key for pair in task.pass_equal for key in pair}
    if not isinstance(headline, dict) or not required.issubset(headline):
        raise ValueError("invalid or incomplete headline")
    if any(type(headline[key]) is not int or headline[key] < 0 for key in required):
        raise ValueError("invalid headline counter")
    # A scorer may explicitly report an unmeasured flag as null. It
    # cannot satisfy pass_true, but it is a valid result.
    if not all(
        key in headline and (headline[key] is None or isinstance(headline[key], bool))
        for key in task.pass_true
    ):
        raise ValueError("invalid headline flag")
    return headline
