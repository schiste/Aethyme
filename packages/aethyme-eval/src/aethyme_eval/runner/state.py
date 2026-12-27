"""The run directory: one atomically replaced state file, one runner at a time."""

from __future__ import annotations

import fcntl
import os
import uuid
from contextlib import ExitStack, contextmanager
from pathlib import Path

from .slot_paths import LOCK, check_layout, check_root
from ..shared.jsonl import write_json
from .checkpoint import read_checkpoint
from .model import SuiteError
from .slots import owned


def lock(directory) -> object:
    """An exclusive lock that lasts as long as the returned file object."""
    directory = Path(directory).resolve()
    check_root(directory)
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / LOCK
    with ExitStack() as stack:
        handle = stack.enter_context(
            open(path, "a", opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW, 0o600))
        )
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise SuiteError(f"another runner is using {directory}") from error
        # A concurrent outer claim could publish during lock creation.
        check_root(directory)
        stack.pop_all()
        return handle


@contextmanager
def lock_slots(run):
    """The caller holds the run lock. Include previous slots when resuming or cleaning."""
    configured = {Path(path).expanduser().resolve() for _, path in run.slots}
    claimed = {Path(name).resolve() for name in run.state["claimed"]}
    check_layout(run.directory.resolve(), configured | claimed)
    roots = {slot.parent for slot in configured}
    roots.update(slot.parent for slot in claimed if slot.parent.is_dir())
    with ExitStack() as held:
        for root in sorted(roots - {run.directory.resolve()}):
            held.enter_context(lock(root))
        # A previous invocation released its root lock. Check the persisted
        # reservation before the first launch, observation or collection.
        for trial in run.state.get("trials", ()):
            if trial["status"] in ("prepared", "running") and run.suite is not None:
                current = trial["attempts"][-1]
                slot = Path(current["slot"])
                claim_id = current.get("claim_id")
                run_id = run.state.get("run_id")
                if not run_id or not claim_id or not owned(slot, run_id, claim_id=claim_id):
                    raise SuiteError(f"cannot resume: {slot} no longer belongs to this attempt")
        yield


def load(run_dir: Path, suite, trials: list[dict], backend: str) -> dict:
    """The saved state of this run, or a new one. A changed suite is a new run."""
    state = read_checkpoint(run_dir, allow_missing=True)
    if state is not None:
        if (state["suite_digest"], state["backend"]) != (suite.digest, backend):
            raise SuiteError(f"{run_dir} belongs to another suite version or backend")
        if len(state["trials"]) != len(trials) or any(
            old[key] != new[key]
            for old, new in zip(state["trials"], trials, strict=True)
            for key in ("id", "task", "arm", "provider", "position", "repetition")
        ):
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
