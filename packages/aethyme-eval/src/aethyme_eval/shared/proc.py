"""Bounded child processes that take their whole process tree with them."""

from __future__ import annotations

import os
import signal
import subprocess


def kill_group(process: subprocess.Popen) -> None:
    """Kill a child started with `start_new_session=True`, and everything under it."""
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        return
    except PermissionError:
        # Do not leave the direct child running or wait on group-owned pipes.
        process.kill()
        process.wait()
        raise


def run_bounded(argv, *, timeout, **kwargs) -> subprocess.CompletedProcess:
    """`subprocess.run` with a deadline that also stops grandchildren.

    A timed-out run returns exit code 124 and whatever had been captured.
    """
    if kwargs.pop("capture_output", False):
        kwargs.update(stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    kwargs.setdefault("stdin", subprocess.DEVNULL)
    with subprocess.Popen(argv, start_new_session=True, **kwargs) as process:
        try:
            stdout, stderr = process.communicate(timeout=timeout)
            code = process.returncode
        except subprocess.TimeoutExpired:
            kill_group(process)
            stdout, stderr = process.communicate()
            code = 124
        except BaseException:
            kill_group(process)
            raise
    return subprocess.CompletedProcess(argv, code, stdout, stderr)
