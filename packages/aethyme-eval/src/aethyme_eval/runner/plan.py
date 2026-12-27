"""Expand a suite into paired trials in a seeded, position-balanced order."""

from __future__ import annotations

import random

from .model import Suite, SuiteError


def select_arms(suite: Suite, wanted) -> list[str]:
    unknown = set(wanted or ()) - set(suite.arms)
    if unknown:
        raise SuiteError(f"unknown arm: {sorted(unknown)}")
    return [
        name for name, arm in suite.arms.items() if (name in wanted if wanted else not arm.opt_in)
    ]


def expand(suite: Suite, arms: list[str]) -> list[dict]:
    """A block is one (task, provider, repetition); it runs every arm once.

    Arm orders are rotations of the arm list dealt evenly over the blocks, so
    each arm takes each position about equally often.
    """
    if not arms:
        raise SuiteError("no arms selected: select an opt-in arm with --arm")
    if type(suite.repetitions) is not int or suite.repetitions <= 0:
        raise SuiteError("suite.repetitions must be a positive integer")
    blocks = [
        (task.name, provider, repetition)
        for task in suite.tasks.values()
        for provider in (task.providers or ("slots",))
        for repetition in range(1, suite.repetitions + 1)
    ]
    if not blocks:
        raise SuiteError("the suite has no trials")
    rng = random.Random(suite.seed)
    rng.shuffle(blocks)
    orders = [arms[i % len(arms) :] + arms[: i % len(arms)] for i in range(len(blocks))]
    rng.shuffle(orders)
    trials = []
    for (task, provider, repetition), order in zip(blocks, orders, strict=True):
        for position, arm in enumerate(order):
            trials.append(
                {
                    "id": f"{task}.{provider}.r{repetition}.{arm}",
                    "task": task,
                    "arm": arm,
                    "provider": provider,
                    "repetition": repetition,
                    "position": position,
                    "status": "pending",
                    "outcome": None,
                    "attempts": [],
                }
            )
    return trials


def agents_needed(suite: Suite, trial: dict) -> int:
    return len(suite.tasks[trial["task"]].slots) or 1


def check_limits(suite: Suite, trials: list[dict]) -> None:
    """Refuse before anything starts: no limits, too many trials, or too few seats."""
    limits = suite.limits
    if limits is None:
        raise SuiteError("refusing to start agents: the suite has no [limits] section")
    if len(trials) > limits.max_trials:
        raise SuiteError(f"the suite expands to {len(trials)} trials, limit is {limits.max_trials}")
    seats = max(agents_needed(suite, trial) for trial in trials)
    if seats > limits.max_agents:
        raise SuiteError(f"a trial needs {seats} agents at once, max_agents is {limits.max_agents}")
