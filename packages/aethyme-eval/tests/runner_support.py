"""A throwaway suite for runner tests: fake agents, tiny timings, no real home."""

from __future__ import annotations

import json
from pathlib import Path

from aethyme_eval.cli import main

CHECK = """import os, unittest
from pathlib import Path
class Answer(unittest.TestCase):
    def test_answer(self):
        self.assertEqual((Path(os.environ["EVAL_WORKSPACE"]) / "result.txt").read_text(), "42")
"""


def write_suite(folder: Path, *, limits: str = "", fake: str = "", arms: str = "") -> Path:
    (folder / "hidden_answer.py").write_text(CHECK)
    limits = limits or "max_trials = 8\nmax_wall_seconds = 60\nmax_tokens = 100000"
    body = f"""[suite]
name = "t"
[limits]
{limits}
poll_seconds = 0.02
quiet_seconds = 0.05
[providers.claude]
cli = "claude"
model = "haiku"
[arms.control]
control = true
{arms}
[tasks.answer]
prompt = "Write 42 into result.txt."
providers = ["claude"]
check = "hidden_answer.py"
[fake.default]
files = {{ "result.txt" = "42" }}
{fake}
"""
    (folder / "suite.toml").write_text(body)
    return folder / "suite.toml"


def run_suite(folder: Path, suite: Path, *extra: str) -> tuple:
    """`(exit code, report or None, state or None)` of one fake run."""
    directory = folder / "run"
    code = main(
        [
            "run",
            str(suite),
            "--backend",
            "fake",
            "--run-dir",
            str(directory),
            "--work-root",
            str(folder / "work"),
            *extra,
        ]
    )
    found = [directory / name for name in ("report.json", "state.json")]
    return (code, *[json.loads(p.read_text()) if p.is_file() else None for p in found])
