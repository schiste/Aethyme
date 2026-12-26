"""Non-reaping process observation keeps a group ID reserved until close."""

from __future__ import annotations

import errno
import os
import select
import signal
import subprocess
import sys
from contextlib import closing

from ..shared.proc import kill_group as signal_group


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
    with closing(select.kqueue()) as queue:
        try:
            events = queue.control([event], 1, 0)
        except ProcessLookupError:
            return True
    if not events:
        return False
    result = events[0]
    # kevent can report a failed registration in the event list. The
    # returned change still carries the requested NOTE_EXIT flag.
    if result.flags & select.KQ_EV_ERROR:
        if result.data == errno.ESRCH:
            return True
        raise OSError(result.data, os.strerror(result.data))
    return bool(result.fflags & select.KQ_NOTE_EXIT)


def require_group_gone(pid: int) -> None:
    """Probe a group whose leader may have been reaped or its PID reused."""
    if type(pid) is not int or pid <= 0:
        raise OSError("invalid process group")
    try:
        os.killpg(pid, 0)
    except ProcessLookupError:
        return
    raise OSError(f"headless process group {pid} is still active")


def kill_group(process: subprocess.Popen) -> None:
    """On Darwin an already exited, unreaped leader can cause killpg to report EPERM."""
    try:
        signal_group(process)
    except PermissionError as denied:
        if (
            sys.platform != "darwin"
            or denied.errno != errno.EPERM
            or process.returncode in (None, -signal.SIGKILL)
        ):
            raise
        # The shared helper reaped the leader. Its ID is no longer reserved.
        # Probe only, and retain the original failure unless the group vanished.
        try:
            require_group_gone(process.pid)
        except OSError as probe_error:
            raise denied from probe_error
