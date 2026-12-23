"""Close this run's tabs and remove its folders, and nothing anyone else made."""

from __future__ import annotations

import json
import shutil
from pathlib import Path

from .collect import close
from .slots import MARKER, owned, reset


def clean(run) -> list[str]:
    """Returns what could not be cleaned. Transcripts stay in the run directory."""
    left = []
    for trial in run.state["trials"]:
        for attempt in trial["attempts"]:
            for agent in attempt["agents"]:
                close(agent, run.backend)
                if agent.get("handle") and not agent.get("closed"):
                    reason = agent.get("close_error", "unknown reason")
                    left.append(f"tab of {agent['key']}: {reason}")
    for name in run.state["claimed"]:
        slot = Path(name)
        if not slot.is_dir():
            continue
        mine = (
            owned(slot) and json.loads((slot / MARKER).read_text())["run_id"] == run.state["run_id"]
        )
        if not mine:
            left.append(f"slot {slot} (no longer this run's)")
            continue
        reset(slot)
        if name in run.state["created_dirs"]:
            shutil.rmtree(slot)
    return left
