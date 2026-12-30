"""Engine binaries under test and the shared held-out runner."""

from __future__ import annotations

import functools
import importlib.util
import os
import sys
from dataclasses import dataclass
from pathlib import Path
from types import ModuleType


@functools.cache
def load_heldout() -> ModuleType:
    """``heldout/run.py``, for running Explore, the answer helpers and the bootstrap."""
    path = Path(__file__).resolve().parent.parent / "heldout" / "run.py"
    spec = importlib.util.spec_from_file_location("heldout_run", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


@dataclass
class Engine:
    label: str
    binary: Path  # aethyme-engine-cli
    env: dict[str, str]

    @property
    def router(self) -> Path:
        """The ``aethyme`` binary released beside the engine; it serves knowledge."""
        return self.binary.with_name("aethyme")


def environment(cache: Path) -> dict[str, str]:
    """The caller's environment without Aethyme settings, with a private cache."""
    env = {key: value for key, value in os.environ.items() if not key.startswith("AETHYME")}
    env.update(AETHYME_MEASURE_OUTPUT="0", AETHYME_HOST_CACHE_DIR=str(cache))
    return env


def parse_engine(spec: str, cache_root: Path) -> Engine:
    label, sep, raw = spec.partition("=")
    path = Path(raw).expanduser().resolve()
    if not sep or not label.replace(".", "").replace("-", "").isalnum() or not path.is_file():
        raise SystemExit(f"--engine expects LABEL=PATH to an engine binary, got {spec!r}")
    return Engine(label, path, environment(cache_root / label))
