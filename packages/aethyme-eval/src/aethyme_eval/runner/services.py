"""Processes an arm needs while its agents run, such as a local merge queue."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

from ..shared.proc import kill_group


def start(running: dict, key: str, commands, values: dict, attempt_dir: Path) -> None:
    for index, command in enumerate(commands):
        argv = [part.format(**values) for part in command]
        with (attempt_dir / f"service-{index}.log").open("ab") as log:
            process = subprocess.Popen(
                argv,
                stdin=subprocess.DEVNULL,
                stdout=log,
                env=dict(os.environ),
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        running.setdefault(key, []).append(process)


def stop(running: dict, key: str) -> None:
    for process in running.pop(key, []):
        kill_group(process)
        process.wait()
