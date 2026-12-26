"""Keep seats filled, watch the agents, and save the state after every step."""

from __future__ import annotations

import time
from pathlib import Path

from . import attempt, model, services, state
from .finish import abort_siblings, finish
from .fixture import values_for
from .limits import exceeded, live_usage, tokens_used
from .plan import agents_needed
from .slots import free_slot
from .watch import watch


def fill_seats(run, *, launch: bool) -> None:
    """Start pending trials in plan order while there are free agents and slots."""
    busy = set()
    seats = 0
    for trial in run.state["trials"]:
        if trial["status"] in ("running", "prepared"):
            busy.add(trial["attempts"][-1]["slot"])
        if trial["status"] == "running":
            seats += agents_needed(run.suite, trial)

    for trial in run.state["trials"]:
        if run.state["halted"] or trial["status"] not in ("pending", "prepared"):
            continue
        if trial["status"] == "prepared":
            current = trial["attempts"][-1]
        else:
            slot = free_slot(run.slots, trial["arm"], busy)
            if slot is None:
                continue
        if launch and seats + agents_needed(run.suite, trial) > run.suite.limits.max_agents:
            return
        if trial["status"] == "pending":
            current = attempt.prepare(run, trial, slot)
            busy.add(current["slot"])
        if launch and current["outcome"] is None:
            attempt.launch(run, trial, current)
            seats += agents_needed(run.suite, trial)
        elif current["outcome"]:
            finish(run, trial)
            busy.discard(current["slot"])
        state.save(run.directory, run.state)


def tick(run) -> None:
    """One look at every running agent; finish the attempts that are decided."""
    for trial in [t for t in run.state["trials"] if t["status"] == "running"]:
        current = trial["attempts"][-1]
        arm = run.suite.arms[trial["arm"]]
        if arm.service and trial["id"] not in run.services:  # a resumed run restarts them
            directory = Path(current["directory"])
            values = values_for(run.suite, arm, trial, Path(current["slot"]), directory)
            services.start(run.services, trial["id"], arm.service, values, directory)
        for agent in current["agents"]:
            if agent["outcome"]:
                continue
            if agent["handle"] is None:
                agent.update(
                    outcome="infrastructure_error",
                    detail="interrupted during launch",
                    ended=time.time(),
                )
                continue
            watch(agent, run.backend, run.suite.limits)
            live_usage(agent)
        abort_siblings(current)
        if all(agent["outcome"] for agent in current["agents"]):
            finish(run, trial)
        state.save(run.directory, run.state)


def stop(run, reason: str) -> None:
    """A limit was reached: launch nothing more; over a measured limit, close what runs."""
    run.state["halted"] = reason
    # At exact capacity, block new launches but let the final observed
    # turn settle. An actual overrun still closes every active agent.
    if reason == "token_limit" and tokens_used(run.state)[0] == run.suite.limits.max_tokens:
        return
    if reason == "token_usage_unknown":
        return
    for trial in [t for t in run.state["trials"] if t["status"] == "running"]:
        for agent in trial["attempts"][-1]["agents"]:
            if not agent["outcome"]:
                agent.update(outcome="timed_out", detail=reason, ended=time.time())
        finish(run, trial)


def drive(run, *, launch: bool = True) -> None:
    """Run until nothing is left to do. `launch=False` only prepares what fits the slots."""
    # A trust refusal is terminal for this run. Rebuild the halt from its
    # actual outcome even when loading state written by an older runner.
    blocked = next((t for t in run.state["trials"] if t["outcome"] == "blocked_trust"), None)
    run.state["halted"] = (
        model.TRUST_HALT.format(slot=blocked["attempts"][-1]["slot"]) if blocked else None
    )
    last, stuck = time.monotonic(), 0
    while True:
        reason = exceeded(run)
        if reason:
            stop(run, reason)
        fill_seats(run, launch=launch)
        statuses = [t["status"] for t in run.state["trials"]]
        if not launch or "running" not in statuses:
            if not launch or run.state["halted"] or set(statuses) <= {"done"}:
                break
            stuck += 1
            if stuck > 2:
                run.state["halted"] = "no usable slot for a pending trial"
                break
        else:
            stuck = 0
        time.sleep(run.suite.limits.poll_seconds)
        tick(run)
        now = time.monotonic()
        run.state["active_seconds"] += now - last
        last = now
    state.save(run.directory, run.state)
