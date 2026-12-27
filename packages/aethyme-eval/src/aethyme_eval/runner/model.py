"""The suite vocabulary and the closed set of trial outcomes."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

TRUST_HALT = (
    "blocked_trust in {slot}: answer the CLI trust question there yourself, "
    "then use run-clean on the blocked run and start with a new --run-dir"
)

OUTCOMES = (
    "completed",
    "failed_task",
    "timed_out",
    "blocked_trust",
    "blocked_approval",
    "launch_failed",
    "rate_limited",
    "infrastructure_error",
)
RETRYABLE = ("launch_failed", "infrastructure_error")
# A trial with one of these says nothing about the arm, so its sibling agents are stopped.
ABORTING = (*RETRYABLE, "blocked_trust")
# An agent may finish before its task is scored. Its usage still counts.
SPENT_WITHOUT_EVIDENCE = ("done", *(name for name in OUTCOMES if name not in ABORTING))


class SuiteError(ValueError):
    """The suite or the command line asks for something the runner will not do."""


@dataclass(frozen=True)
class Limits:
    max_trials: int
    max_wall_seconds: float
    max_tokens: int
    max_agents: int = 2
    trial_deadline_seconds: float = 900
    stall_seconds: float = 240
    quiet_seconds: float = 10
    launch_grace_seconds: float = 90
    poll_seconds: float = 3


@dataclass(frozen=True)
class Provider:
    name: str
    cli: str
    model: str | None = None
    args: tuple = ()
    env: dict = field(default_factory=dict)


@dataclass(frozen=True)
class Arm:
    name: str
    control: bool = False
    env: dict = field(default_factory=dict)
    setup: tuple = ()
    aethyme: str | None = None
    aethyme_sha256: str | None = None
    intends: tuple = ()
    start: str | None = None
    opt_in: bool = False  # runs only when named with --arm: it needs an operator step
    service: tuple = ()
    after: tuple = ()
    vars: dict = field(default_factory=dict)


@dataclass(frozen=True)
class Task:
    name: str
    prompt: str = ""
    fixture: Path | None = None
    check: Path | None = None
    providers: tuple = ()
    slots: dict = field(default_factory=dict)
    plan: tuple = ()
    score: tuple = ()
    pass_equal: tuple = ()
    pass_true: tuple = ()


@dataclass(frozen=True)
class Suite:
    name: str
    path: Path
    digest: str
    seed: int
    repetitions: int
    start: str
    limits: Limits | None
    providers: dict
    arms: dict
    tasks: dict
    fake: dict
