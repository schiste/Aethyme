"""Resolve a trial event before its side effects, commit at the existing save point."""

from .model import SuiteError


class InvalidStateTransitionError(SuiteError):
    """The trial cannot accept this event for its current attempt."""


# Finish chooses between the two destinations only after scoring.
DESTINATIONS = {
    ("pending", "prepare"): {"success": "prepared"},
    ("prepared", "launch"): {"success": "running"},
    ("prepared", "finish"): {"retry": "pending", "final": "done"},
    ("running", "finish"): {"retry": "pending", "final": "done"},
}


def transition(trial: dict, event: str, attempt: dict | None = None) -> dict[str, str]:
    status = trial["status"]
    targets = DESTINATIONS.get((status, event))
    if targets and event == "prepare":
        return targets
    if targets and trial["attempts"]:
        current = trial["attempts"][-1]
        if event == "launch":
            if current is attempt and not current["launched"] and current["outcome"] is None:
                return targets
        elif status == "prepared":
            if not current["launched"] and current["outcome"] == "infrastructure_error":
                return targets
        elif current["launched"] and all(agent["outcome"] for agent in current["agents"]):
            return targets
    raise InvalidStateTransitionError(f"cannot {event} trial in state {status}")
