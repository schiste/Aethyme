"""End an attempt: close its agents, keep its results, decide whether to retry."""

from __future__ import annotations

import shutil
import time
from pathlib import Path

from . import services
from .collect import collect
from .model import ABORTING, RETRYABLE
from .scoring import score_plan
from .transitions import transition


def abort_siblings(attempt: dict) -> None:
    """A trial one agent could not take part in says nothing: stop the others."""
    bad = next((a for a in attempt["agents"] if a["outcome"] in ABORTING), None)
    for agent in attempt["agents"] if bad else []:
        if not agent["outcome"]:
            agent.update(
                outcome=bad["outcome"], detail="stopped with its sibling agent", ended=time.time()
            )


def worst(attempt: dict) -> str:
    """Pick the failure that governs retry, preserving the attempt outcome otherwise."""
    found = {agent["outcome"] for agent in attempt["agents"]}
    for outcome in (
        "infrastructure_error",
        "launch_failed",
        "blocked_trust",
        "blocked_approval",
        "rate_limited",
        "timed_out",
    ):
        if outcome in found:
            return outcome
    return attempt["outcome"] or "done"


def hook_ran(attempt: dict) -> bool:
    """Aethyme's global hook creates its broker database in any new repository."""
    places = {attempt["slot"], *[agent["repo"] for agent in attempt["agents"]]}
    return any((Path(place) / ".aethyme" / "broker.db").exists() for place in places)


def finish(run, trial: dict) -> None:
    targets = transition(trial, "finish")
    attempt = trial["attempts"][-1]
    directory = Path(attempt["directory"])
    for agent in attempt["agents"]:
        collect(agent, run.backend, directory)
        agent.pop("launch_env", None)
    services.stop(run.services, trial["id"])
    attempt.update(ended=time.time(), hook_ran=hook_ran(attempt), outcome=worst(attempt))
    task = run.suite.tasks[trial["task"]]
    if task.plan and attempt["agents"]:
        score_plan(run, trial, attempt)
        if attempt["outcome"] == "done" and "score_error" in attempt:
            attempt.update(outcome="infrastructure_error", detail=attempt["score_error"])
    elif attempt["agents"] and Path(attempt["agents"][0]["repo"]).is_dir():
        shutil.copytree(
            attempt["agents"][0]["repo"], directory / "result", symlinks=True, dirs_exist_ok=True
        )
    retry = attempt["outcome"] in RETRYABLE and len(trial["attempts"]) < 2
    trial.update(
        status=targets["retry" if retry else "final"],
        outcome=None if retry else attempt["outcome"],
    )
    if attempt["outcome"] == "blocked_trust":
        run.state["halted"] = (
            f"blocked_trust in {attempt['slot']}: open the CLI there once and "
            "answer its trust question yourself, then run the same command again"
        )
