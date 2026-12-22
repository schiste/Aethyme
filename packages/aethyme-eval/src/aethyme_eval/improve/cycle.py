"""One-command local dry replay of operator-provided measurements."""

from . import execute


def cycle(path, bundle):
    state = execute(path, "plan", bundle["plan"])
    if state["duplicate_rejected"]:
        return state
    for action in ("baseline", "run", "compare", "verify"):
        state = execute(
            path, action, bundle.get(action, {}) | {"id": state["id"], "pin": state["pin"]}
        )
    return state
