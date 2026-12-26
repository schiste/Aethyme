"""Read the same run checkpoint before recovery or destructive cleanup."""

from __future__ import annotations

import json
import math
import os
import stat
from pathlib import Path

from .model import OUTCOMES, SuiteError


def _unique_fields(fields):
    result = dict(fields)
    if len(fields) != len(result):
        raise ValueError("duplicate checkpoint field")
    return result


def _trial_valid(trial, claimed, backend):
    status, attempts = trial["status"], trial["attempts"]
    if status not in ("pending", "prepared", "running", "done"):
        return False
    if not isinstance(attempts, list) or (not attempts and status != "pending"):
        return False
    if not all(isinstance(trial[k], str) for k in ("id", "task", "arm", "provider")):
        return False
    if type(trial["position"]) is not int or type(trial["repetition"]) is not int:
        return False
    if trial["outcome"] not in (None, "done", *OUTCOMES):
        return False
    if (status == "done") != (trial["outcome"] is not None):
        return False
    for number, attempt in enumerate(attempts, start=1):
        if attempt["number"] != number or attempt["slot"] not in claimed:
            return False
        if not isinstance(attempt["agents"], list) or type(attempt["launched"]) is not bool:
            return False
        if not isinstance(attempt["directory"], str) or not Path(attempt["directory"]).is_absolute():
            return False
        for agent in attempt["agents"]:
            if type(agent["closed"]) is not bool or not isinstance(agent["key"], str):
                return False
            handle = agent["handle"]
            if handle is None:
                continue  # Launch can be interrupted before this seat starts.
            if not isinstance(handle, dict):
                return False
            if backend == "headless":
                if type(handle["pid"]) is not int or handle["pid"] <= 0 or not handle["output"]:
                    return False
            elif not handle["tab_id"] or (backend == "fake" and not handle["fake"]):
                return False
    if status in ("prepared", "running"):
        current = attempts[-1]
        if current["launched"] != (status == "running"):
            return False
        if not current["agents"] and current["outcome"] != "infrastructure_error":
            return False
    return True


def _valid(state):
    if not isinstance(state, dict) or state["backend"] not in ("fake", "headless", "chau7"):
        return False
    if not all(isinstance(state[k], str) and state[k] for k in ("suite_digest", "run_id")):
        return False
    seconds = state["active_seconds"]
    if type(seconds) not in (int, float) or not math.isfinite(seconds) or seconds < 0:
        return False
    claimed, created, trials = state["claimed"], state["created_dirs"], state["trials"]
    if not all(isinstance(items, list) for items in (claimed, created, trials)) or not trials:
        return False
    paths = set(claimed)
    if len(paths) != len(claimed) or not paths.issuperset(created):
        return False
    for name in paths:
        if not isinstance(name, str) or not Path(name).is_absolute() or str(Path(name).resolve()) != name:
            return False
    return all(_trial_valid(t, paths, state["backend"]) for t in trials)


def read_checkpoint(directory: Path, *, allow_missing: bool = False):
    """Missing is a new run only for 'run'. Invalid data never grants cleanup permission."""
    path = directory / "state.json"
    try:
        try:
            mode = path.lstat().st_mode
        except FileNotFoundError:
            if allow_missing:
                return None
            raise
        if not stat.S_ISREG(mode):
            raise ValueError("not a regular checkpoint")
        with open(
            path,
            encoding="utf-8",
            opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW),
        ) as stream:
            saved = json.load(stream, object_pairs_hook=_unique_fields)
        if not _valid(saved):
            raise ValueError("invalid run state")
    except (OSError, ValueError, TypeError, KeyError, OverflowError, RuntimeError) as error:
        # The checkpoint may include credentials. Never include its contents in errors.
        raise SuiteError(f"missing, unreadable or invalid run checkpoint: {path}") from error
    return saved
