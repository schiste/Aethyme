"""`claude -p` / `codex exec` as a child process, for bulk runs or when Chau7 is down."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

from ..shared.proc import kill_group
from .headless_status import exited_without_reaping, require_group_gone


class HeadlessBackend:
    name = "headless"
    headless = True

    def __init__(self):
        self.processes = {}

    def launch(self, spec: dict, record) -> None:
        prompt = Path(spec["prompt_file"]).read_text(encoding="utf-8")
        env = {**os.environ, **spec["env"]}
        if spec["path"]:
            env["PATH"] = spec["path"] + os.pathsep + env.get("PATH", "")
        out = Path(spec["attempt_dir"]) / f"{spec['slot']}.output"
        process = None
        try:
            with out.open("wb") as stream:
                process = subprocess.Popen(
                    [*spec["argv"], prompt],
                    cwd=spec["cwd"],
                    env=env,
                    stdin=subprocess.DEVNULL,
                    stdout=stream,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
            self.processes[process.pid] = process
            record({"pid": process.pid, "output": str(out)})
        except BaseException as error:
            # The stream can fail to close before the child is in self.processes.
            if process is not None:
                try:
                    if process.returncode is None:
                        kill_group(process)
                    process.wait()
                    if self.processes.get(process.pid) is process:
                        del self.processes[process.pid]
                except BaseException as cleanup_error:
                    raise error from cleanup_error
            raise

    def observe(self, spec: dict, handle: dict) -> dict:
        process = self.processes.get(handle["pid"])
        if process is not None:
            exited = exited_without_reaping(process)
        else:  # started by an interrupted runner: look, never signal
            try:
                os.kill(handle["pid"], 0)
                exited = False
            except ProcessLookupError:
                exited = True
        output = Path(handle["output"])
        screen = output.read_text(errors="replace")[-4000:] if output.is_file() else ""
        return {"screen": screen, "exited": exited}

    def close(self, spec: dict, handle: dict) -> None:
        """Only a process this runner started is killed; a recorded pid may have been reused."""
        process = self.processes.get(handle.get("pid"))
        if process is not None:
            if process.returncode is None:
                kill_group(process)
            else:
                # A denied group signal can reap only the leader. On retry
                # we may probe the old group ID but can no longer kill it.
                require_group_gone(process.pid)
            process.wait()
            del self.processes[process.pid]
        else:
            require_group_gone(handle.get("pid"))
