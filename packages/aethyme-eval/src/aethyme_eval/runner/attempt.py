"""Start one attempt of a trial: claim and fill a slot, then launch its agents."""

from __future__ import annotations

import time
import uuid
from pathlib import Path

from . import services, slots, state
from .chau7 import Chau7Error
from .fingerprint import fingerprint
from .finish import abort_siblings
from .fixture import fill, values_for
from .model import SuiteError
from .spec import agent_record, seats
from .transitions import transition


def prepare(run, trial: dict, slot: Path) -> dict:
    """Reset the slot and build the attempt record. Nothing is launched."""
    target = transition(trial, "prepare")["success"]
    suite, number = run.suite, len(trial["attempts"]) + 1
    claim_id = uuid.uuid4().hex
    slot = slots.claim(
        slot, run.state, claim_id, checkpoint=lambda: state.save(run.directory, run.state)
    )
    slots.reset(slot, run_id=run.state["run_id"], claim_id=claim_id)
    directory = run.attempt_dir(trial, number)
    attempt = {
        "number": number,
        "claim_id": claim_id,
        "slot": str(slot),
        "directory": str(directory),
        "agents": [],
        "outcome": None,
        "launched": False,
        "setup": None,
        "check_passed": None,
    }
    arm, task = suite.arms[trial["arm"]], suite.tasks[trial["task"]]
    start = arm.start or suite.start
    try:
        repo, plan, pinned = fill(suite, trial, slot, directory)
        for seat in seats(task, trial["provider"], plan, repo, slot, start):
            provider = suite.providers[seat["provider"]]
            agent = agent_record(seat, provider, arm, run.backend, directory, pinned)
            agent.update(
                key=f"{trial['id']}.{number}.{seat['slot']}",
                task=task.name,
                arm=arm.name,
                attempt=number,
            )
            attempt["agents"].append(agent)
        attempt["setup"] = fingerprint(
            attempt["agents"], arm, start, live=run.backend.name != "fake"
        )
    except (RuntimeError, OSError) as error:
        attempt.update(outcome="infrastructure_error", detail=str(error)[:300], agents=[])
    trial["attempts"].append(attempt)  # only now: a half-prepared attempt is redone
    trial["status"] = target
    return attempt


def launch(run, trial: dict, attempt: dict) -> None:
    """Every agent's handle is saved before its command runs, so none is orphaned."""
    target = transition(trial, "launch", attempt)["success"]
    suite = run.suite
    arm, directory = suite.arms[trial["arm"]], Path(attempt["directory"])
    attempt.update(launched=True, started=time.time())
    trial["status"] = target
    services.start(
        run.services,
        trial["id"],
        arm.service,
        values_for(suite, arm, trial, Path(attempt["slot"]), directory),
        directory,
    )
    for agent in attempt["agents"]:

        def record(handle, agent=agent):
            agent.update(handle=handle, started=time.time(), last_progress=time.time())
            state.save(run.directory, run.state)

        agent.update(started=time.time(), last_progress=time.time())
        spec = {**agent, "env": agent["launch_env"]}
        try:
            run.backend.launch(spec, record)
        except SuiteError:
            raise
        except (Chau7Error, OSError) as error:
            agent.update(outcome="launch_failed", detail=str(error)[:200], ended=time.time())
            break
    abort_siblings(attempt)
    state.save(run.directory, run.state)
