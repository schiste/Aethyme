"""Refuse overlapping work before either runner can invalidate the other's locks."""

from __future__ import annotations

import os
from pathlib import Path

from .model import SuiteError

# Neutral names: an agent starting here should not learn that it is measured.
MARKER = ".work-slot.json"
LOCK = ".eval-runner.lock"


def check_root(directory: Path) -> None:
    """A lock under a reserved slot would be disposable to the other runner."""
    for parent in (directory, *directory.parents):
        try:
            (parent / MARKER).lstat()
        except FileNotFoundError:
            continue
        except OSError as error:
            raise SuiteError(f"cannot check slot ownership at {parent}") from error
        raise SuiteError(f"refusing runner directory {directory} inside slot {parent}")


def check_layout(directory: Path, paths: set[Path]) -> None:
    """Catch overlaps within one plan even before the first marker exists."""
    if directory in paths or not paths.isdisjoint(directory.parents):
        raise SuiteError("run directory cannot be inside a work slot")
    if any(not paths.isdisjoint(slot.parents) for slot in paths):
        raise SuiteError("work slots cannot contain one another")


def _unreadable(error: OSError) -> None:
    raise SuiteError(f"cannot inspect slot contents at {error.filename}") from error


def check_contents(slot: Path) -> None:
    """Protect legacy reservations and locks created while a claim was being prepared."""
    for directory, dirs, files in os.walk(slot, onerror=_unreadable, followlinks=False):
        if LOCK in files or LOCK in dirs:
            raise SuiteError(f"refusing to remove a runner lock in {directory}")
        if directory != str(slot) and (MARKER in files or MARKER in dirs):
            raise SuiteError(f"refusing to remove a nested slot in {directory}")
