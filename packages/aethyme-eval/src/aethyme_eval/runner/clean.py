"""Close this run's tabs and remove its folders, and nothing anyone else made."""

from __future__ import annotations

import shutil
from pathlib import Path

from ..shared.jsonl import write_json
from .collect import close
from .model import SuiteError
from .slots import MARKER, OWNER, owned, reset


def close_agents(run) -> list[str]:
    """Attempt every close before considering any workspace disposable."""
    left = []
    for trial in run.state["trials"]:
        for attempt in trial["attempts"]:
            for agent in attempt["agents"]:
                close(agent, run.backend)
                if agent.get("handle") and not agent.get("closed"):
                    reason = agent.get("close_error", "unknown reason")
                    left.append(f"tab of {agent['key']}: {reason}")
    return left


def clean(run) -> list[str]:
    """Returns what could not be cleaned. Transcripts stay in the run directory."""
    left = close_agents(run)
    if left:
        return left
    run_id = run.state.get("run_id")
    if not isinstance(run_id, str) or not run_id:
        return [*left, "cannot clean slots without a run ID"]
    for name in run.state["claimed"]:
        slot = Path(name)
        if not slot.is_dir():
            continue
        try:
            if owned(slot, released=True):
                continue
            reset(slot, run_id=run_id)
            if name in run.state["created_dirs"]:
                shutil.rmtree(slot)
            else:
                write_json(slot / MARKER, {"owner": OWNER, "released": True}, private=True)
        except (SuiteError, OSError) as error:
            left.append(f"cleanup of {slot} failed: {error}")
    return left
