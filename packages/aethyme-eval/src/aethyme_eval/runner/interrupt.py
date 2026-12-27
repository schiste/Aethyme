"""Stop cleanly: Chau7 lets only the connection that opened a tab close it.

A later process would need the user's confirmation for every tab, so a stopped
runner closes its own tabs before it exits.
"""

from __future__ import annotations

import signal
import time
from collections.abc import Iterator
from contextlib import ExitStack, contextmanager

from .finish import finish


def raise_interrupt(_number, _frame) -> None:
    raise KeyboardInterrupt


@contextmanager
def treat_termination_as_interrupt() -> Iterator[None]:
    """Route `kill` and a closed terminal through Ctrl-C handling during the run."""
    with ExitStack() as restore:
        for name in (signal.SIGTERM, signal.SIGHUP):
            previous = signal.signal(name, raise_interrupt)
            restore.callback(signal.signal, name, previous)
        yield


def end_running(run) -> None:
    """Close every running attempt; one with a retry left starts again on resume."""
    for trial in [t for t in run.state["trials"] if t["status"] == "running"]:
        for agent in trial["attempts"][-1]["agents"]:
            if not agent["outcome"]:
                agent.update(
                    outcome="infrastructure_error", detail="runner stopped", ended=time.time()
                )
        finish(run, trial)
