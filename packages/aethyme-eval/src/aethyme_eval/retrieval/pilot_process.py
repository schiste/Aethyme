"""Bounded subprocess transport for trusted offline adapter scripts."""

import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path


def invoke(script: Path, request, workspace, isolated, limits, timeout):
    """Return a structured response and elapsed wall time, or a failure reason."""
    home = isolated / "home"
    home.mkdir()
    for name in ("cache", "history", "tmp"):
        (home / name).mkdir()
    env = {
        "HOME": str(home),
        "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_STATE_HOME": str(home / "history"),
        "TMPDIR": str(home / "tmp"),
        "PATH": os.defpath,
        "AETHYME_PILOT_OFFLINE": "1",
    }

    # Apply limits in the child interpreter before running trusted adapter code.
    launcher = (
        "import resource, runpy, sys; "
        "cap, cpu = map(int, sys.argv[1:3]); "
        "resource.setrlimit(resource.RLIMIT_FSIZE, (cap, cap)); "
        "resource.setrlimit(resource.RLIMIT_CPU, (cpu, cpu)); "
        "sys.argv = sys.argv[3:]; runpy.run_path(sys.argv[0], run_name='__main__')"
    )
    started = time.monotonic()
    with (
        (isolated / "stdout").open("w+b") as output,
        (isolated / "stderr").open("wb") as error,
    ):
        process = subprocess.Popen(
            [
                sys.executable,
                "-I",
                "-c",
                launcher,
                str(limits["max_output_bytes"]),
                str(limits["attempt_seconds"]),
                str(script),
            ],
            cwd=workspace,
            env=env,
            stdin=subprocess.PIPE,
            stdout=output,
            stderr=error,
            start_new_session=True,
        )
        reason = None
        try:
            process.communicate(json.dumps(request, allow_nan=False).encode(), timeout=timeout)
            if process.returncode:
                reason = "adapter_failed"
        except subprocess.TimeoutExpired:
            reason = "adapter_timeout"
        finally:
            # Remove worker children as well, even after normal parent exit.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
        elapsed = (time.monotonic() - started) * 1000
        if reason:
            return None, elapsed, reason
        output.seek(0)
        data = output.read(limits["max_output_bytes"] + 1)
        if len(data) >= limits["max_output_bytes"]:
            return None, elapsed, "adapter_output_limit"
        try:
            response = json.loads(data)
        except (ValueError, RecursionError):
            return None, elapsed, "adapter_invalid_json"
        if not isinstance(response, dict):
            return None, elapsed, "adapter_invalid_json"
        return response, elapsed, None
