"""Stop cleanly: Chau7 lets only the connection that opened a tab close it.

A later process would need the user's confirmation for every tab, so a stopped
runner closes its own tabs before it exits.
"""

from __future__ import annotations

import signal
import time

from .finish import finish


def raise_interrupt(_number, _frame) -> None:
    raise KeyboardInterrupt


def treat_termination_as_interrupt() -> None:
    """`kill` and a closed terminal then take the same path as Ctrl-C."""
    for name in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(name, raise_interrupt)


def end_running(run) -> None:
    """Close every running attempt; one with a retry left starts again on resume."""
    for trial in [t for t in run.state["trials"] if t["status"] == "running"]:
        for agent in trial["attempts"][-1]["agents"]:
            if not agent["outcome"]:
                agent.update(
                    outcome="infrastructure_error", detail="runner stopped", ended=time.time()
                )
        finish(run, trial)
