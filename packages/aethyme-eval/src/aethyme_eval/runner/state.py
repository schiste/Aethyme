"""The run directory: one atomically replaced state file, one runner at a time."""

from __future__ import annotations

import fcntl
import uuid
from pathlib import Path

from ..shared.jsonl import write_json
from .model import SuiteError


def lock(directory) -> object:
    """An exclusive lock that lasts as long as the returned file object."""
    Path(directory).mkdir(parents=True, exist_ok=True)
    handle = (Path(directory) / ".eval-runner.lock").open("w")
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError as error:
        handle.close()
        raise SuiteError(f"another runner is using {directory}") from error
    return handle


def load(run_dir: Path, suite, trials: list[dict], backend: str) -> dict:
    """The saved state of this run, or a new one. A changed suite is a new run."""
    path = run_dir / "state.json"
    if path.is_file():
        import json

        state = json.loads(path.read_text(encoding="utf-8"))
        if (state["suite_digest"], state["backend"]) != (suite.digest, backend):
            raise SuiteError(f"{run_dir} belongs to another suite version or backend")
        if [t["id"] for t in state["trials"]] != [t["id"] for t in trials]:
            raise SuiteError(f"{run_dir} was planned with a different arm selection")
        return state
    return {
        "run_id": uuid.uuid4().hex[:12],
        "suite": str(suite.path),
        "suite_digest": suite.digest,
        "backend": backend,
        "active_seconds": 0.0,
        "halted": None,
        "created_dirs": [],
        "claimed": [],
        "trials": trials,
    }


def save(run_dir: Path, state: dict) -> None:
    write_json(run_dir / "state.json", state, private=True)
