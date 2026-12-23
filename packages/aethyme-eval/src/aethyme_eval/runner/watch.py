"""One look at one agent: progress, end of turn, a blocking prompt, or a deadline."""

from __future__ import annotations

import time

from .chau7 import Chau7Error
from .nativelog import find_logs
from .screen import classify
from .turn import turn_state


def progress(agent: dict, now: float) -> str:
    """Note log growth and return the turn state."""
    logs = find_logs(agent)
    size = sum(path.stat().st_size for path in logs)
    if size != agent.get("log_bytes", 0):
        agent.update(log_bytes=size, last_progress=now)
    agent["log_files"] = [str(path) for path in logs]
    return turn_state(agent["cli"], logs)


def look(agent: dict, backend, now: float) -> dict | None:
    """The backend's view, or `None` while it cannot be reached."""
    try:
        seen = backend.observe(agent, agent["handle"])
    except (Chau7Error, OSError):
        agent.setdefault("lost_since", now)
        return None
    agent.pop("lost_since", None)
    return seen


def verdict(agent: dict, state: str, seen: dict | None, limits, now: float) -> tuple | None:
    """`(outcome, detail)` once decided; `done` means the turn ended and is yet to be scored."""
    quiet = now - agent["last_progress"]
    age = now - agent["started"]
    if state == "done" and (quiet >= limits.quiet_seconds or (seen or {}).get("exited")):
        return "done", "turn ended"
    if state == "done":
        return None  # ended; wait for the log to go quiet before judging anything else
    if state == "rate_limited":
        return "rate_limited", "native log"
    if state == "error" and quiet >= limits.quiet_seconds:
        return "infrastructure_error", "error in native log"
    if seen is None:  # silence proves nothing while the screen cannot be read
        if now - agent["lost_since"] >= limits.stall_seconds:
            return "infrastructure_error", "backend unreachable"
        return ("timed_out", "deadline") if age >= limits.trial_deadline_seconds else None
    if state == "none" or quiet >= limits.quiet_seconds:
        found = classify(seen["screen"], log_state=state)
        if found:
            return found, "recognised on screen"
    if seen and seen["exited"]:
        if state == "none":
            return "launch_failed", "process ended without a session log"
        return "infrastructure_error", "process ended mid-turn"
    if state == "none" and age >= limits.launch_grace_seconds:
        return "launch_failed", "no session log appeared"
    if age >= limits.trial_deadline_seconds:
        return "timed_out", "deadline"
    if quiet >= limits.stall_seconds:
        return "timed_out", "stalled"
    return None


def watch(agent: dict, backend, limits) -> None:
    now = time.time()
    state = progress(agent, now)
    found = verdict(agent, state, look(agent, backend, now), limits, now)
    if found:
        agent.update(outcome=found[0], detail=found[1], ended=now)
