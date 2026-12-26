"""Non-reaping process observation keeps a group ID reserved until close."""

from __future__ import annotations

import os
import select
import subprocess


def exited_without_reaping(process: subprocess.Popen) -> bool:
    if process.returncode is not None:
        return True
    if hasattr(os, "waitid"):
        flags = os.WEXITED | os.WNOHANG | os.WNOWAIT
        status = os.waitid(os.P_PID, process.pid, flags)
        return status is not None and status.si_pid == process.pid
    # Older Python builds on macOS expose kqueue but lack waitid.
    event = select.kevent(process.pid, filter=select.KQ_FILTER_PROC,
                          flags=select.KQ_EV_ADD, fflags=select.KQ_NOTE_EXIT)
    with select.kqueue() as queue:
        try:
            return bool(queue.control([event], 1, 0))
        except ProcessLookupError:
            return True


def require_group_gone(pid: int) -> None:
    """A restored handle grants permission to probe, never to terminate."""
    if type(pid) is not int or pid <= 0:
        raise OSError("invalid process group")
    try:
        os.killpg(pid, 0)
    except ProcessLookupError:
        return
    raise OSError(f"headless process group {pid} is still active")
