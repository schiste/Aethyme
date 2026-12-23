"""Fixed, reusable work folders. A folder is emptied only if its marker says it is ours.

The agent CLIs remember trust by path, so a slot keeps the same path from trial
to trial. The runner never grants trust itself.
"""

from __future__ import annotations

import json
import shutil
from pathlib import Path

from ..shared.gitcmd import refuse_inside_git
from .model import SuiteError

# Neutral names: an agent can see the folder it starts in and should not learn it is measured.
MARKER = ".work-slot.json"
OWNER = "work-slot-runner"


def owned(slot: Path) -> bool:
    try:
        return json.loads((slot / MARKER).read_text(encoding="utf-8"))["owner"] == OWNER
    except (OSError, ValueError, KeyError, TypeError):
        return False


def claim(slot: Path, state: dict) -> Path:
    """Create or adopt an empty folder, or re-use one that already carries the marker."""
    slot = Path(slot).expanduser().resolve()
    refuse_inside_git(slot)
    if not slot.exists():
        slot.mkdir(parents=True)
        state["created_dirs"].append(str(slot))
    leftovers = [p for p in slot.iterdir() if p.name != "repo" or any(p.iterdir())]
    if leftovers and not owned(slot):
        raise SuiteError(f"refusing slot {slot}: it holds files and no runner marker")
    marker = {"owner": OWNER, "run_id": state["run_id"]}
    (slot / MARKER).write_text(json.dumps(marker) + "\n", encoding="utf-8")
    if str(slot) not in state["claimed"]:
        state["claimed"].append(str(slot))
    return slot


def reset(slot: Path) -> None:
    """Remove everything but the marker. Never follows a symlink out of the slot."""
    if not owned(slot):
        raise SuiteError(f"refusing to reset {slot}: no runner marker")
    for entry in slot.iterdir():
        if entry.name == MARKER:
            continue
        if entry.is_dir() and not entry.is_symlink():
            shutil.rmtree(entry)
        else:
            entry.unlink()


def free_slot(configured: list, arm: str, busy: set) -> Path | None:
    """`configured` holds (arm or None, path); an arm with its own slots uses only those."""
    own = [path for name, path in configured if name == arm]
    for path in own or [path for name, path in configured if name is None]:
        if str(Path(path).expanduser().resolve()) not in busy:
            return path
    return None
