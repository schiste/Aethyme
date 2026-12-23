"""What every step of one run shares."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from .model import Suite


@dataclass
class Run:
    suite: Suite
    directory: Path
    backend: object
    state: dict
    slots: list  # (arm or None, path)
    services: dict = field(default_factory=dict)

    def attempt_dir(self, trial: dict, number: int) -> Path:
        path = self.directory / "trials" / trial["id"] / f"a{number}"
        path.mkdir(parents=True, exist_ok=True)
        return path
