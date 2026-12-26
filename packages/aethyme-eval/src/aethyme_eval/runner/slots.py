"""Fixed, reusable work folders. A folder is emptied only if its marker says it is ours.

The agent CLIs remember trust by path, so a slot keeps the same path from trial
to trial. The runner never grants trust itself.
"""

from __future__ import annotations

import errno
import json
import shutil
from pathlib import Path

from ..shared.gitcmd import refuse_inside_git
from ..shared.jsonl import write_json
from .model import SuiteError

# Neutral names: an agent can see the folder it starts in and should not learn it is measured.
MARKER = ".work-slot.json"
OWNER = "work-slot-runner"


def owned(slot: Path, run_id: str | None = None, *, claim_id: str | None = None,
          released: bool = False) -> bool:
    if (slot / MARKER).is_symlink():
        return False
    try:
        marker = json.loads((slot / MARKER).read_text(encoding="utf-8"))
    except (FileNotFoundError, ValueError):
        return False
    except OSError as error:
        raise SuiteError(f"cannot read slot marker in {slot}: {error.strerror}") from error
    return (
        isinstance(marker, dict)
        and marker.get("owner") == OWNER
        and (marker.get("released") is True) == released
        and (run_id is None or marker.get("run_id") == run_id)
        and (claim_id is None or marker.get("claim_id") == claim_id)
    )


def claim(slot: Path, state: dict, claim_id: str, *, checkpoint) -> Path:
    """Only reuse another run's slot after it was explicitly cleaned and released."""
    run_id = state.get("run_id")
    if not isinstance(run_id, str) or not run_id:
        raise SuiteError("cannot claim a slot without a run ID")
    slot = Path(slot).expanduser().resolve()
    refuse_inside_git(slot)
    if not slot.exists():
        slot.mkdir(parents=True)
        state["created_dirs"].append(str(slot))
    contents = list(slot.iterdir())
    if not owned(slot, run_id):
        if owned(slot):
            raise SuiteError(f"slot {slot} belongs to another run, use run-clean on that run first")
        if owned(slot, released=True):
            if contents != [slot / MARKER]:
                raise SuiteError(f"refusing slot {slot}: files added after release")
        elif contents and not (
            contents == [slot / "repo"] and not contents[0].is_symlink()
            and contents[0].is_dir() and not any(contents[0].iterdir())
        ):
            raise SuiteError(f"refusing slot {slot}: it holds files and no runner marker")
    if str(slot) not in state["claimed"]:
        state["claimed"].append(str(slot))
    # A kill immediately after publication must leave run-clean able to
    # find the reservation. Cleanup still requires a matching on-disk marker.
    checkpoint()
    marker = {"owner": OWNER, "run_id": run_id, "claim_id": claim_id}
    try:
        # Keep a torn temporary file outside the slot. A new slot with any
        # unrecognized contents cannot safely be reclaimed on resume.
        write_json(slot / MARKER, marker, private=True, staging_dir=slot.parent)
    except OSError as error:
        if error.errno not in (errno.EXDEV, errno.EACCES, errno.EROFS):
            raise
        # A mounted slot or read-only parent requires same-directory staging.
        write_json(slot / MARKER, marker, private=True)
    return slot


def reset(slot: Path, *, run_id: str | None = None, claim_id: str | None = None) -> None:
    """Remove everything but the marker. Never follows a symlink out of the slot."""
    if not owned(slot, run_id, claim_id=claim_id) or not run_id:
        if run_id is not None:
            raise SuiteError(f"slot {slot} (no longer this run's)")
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
