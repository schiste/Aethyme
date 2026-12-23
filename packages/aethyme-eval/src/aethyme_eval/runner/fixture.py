"""Fill a claimed slot for one attempt: a plain task repository, or a task's own plan."""

from __future__ import annotations

import json
import os
from pathlib import Path

from ..shared.leaks import artifacts_present
from .model import SuiteError
from .prepare import make_repository, pinned_aethyme, run_commands


def values_for(suite, arm, trial: dict, slot: Path, attempt_dir: Path) -> dict:
    return {
        **arm.vars,
        "slot": str(slot),
        "suite_dir": str(suite.path.parent),
        "repetition": str(trial["repetition"]),
        "attempt": str(attempt_dir),
        "arm": arm.name,
        "aethyme": str(Path(arm.aethyme).expanduser()) if arm.aethyme else "aethyme",
    }


def fill(suite, trial: dict, slot: Path, attempt_dir: Path) -> tuple:
    """`(repository, plan or None, pinned PATH entry or None)`."""
    task, arm = suite.tasks[trial["task"]], suite.arms[trial["arm"]]
    values = values_for(suite, arm, trial, slot, attempt_dir)
    pinned = pinned_aethyme(arm)
    env = {**os.environ, **arm.env}
    if pinned:
        env["PATH"] = pinned + os.pathsep + env.get("PATH", "")
    if not task.plan:
        return make_repository(task, arm, slot, values, env), None, pinned
    run_commands([task.plan], values, cwd=suite.path.parent, env=env)
    plan = json.loads((slot / "launch_plan.json").read_text(encoding="utf-8"))
    if {s["slot"] for s in plan["slots"]} != set(task.slots):
        raise SuiteError(f"task {task.name}: the plan's slots do not match the suite's")
    for seat in plan["slots"]:
        provider = suite.providers[task.slots[seat["slot"]]]
        if (seat.get("harness"), seat.get("model")) != (provider.cli, provider.model):
            raise SuiteError(f"task {task.name}: slot {seat['slot']} expects another model")
    present = artifacts_present(plan["repo"])
    if arm.control and present:
        raise SuiteError(f"control arm {arm.name} carries Aethyme or agent files: {present}")
    return Path(plan["repo"]), plan, pinned
