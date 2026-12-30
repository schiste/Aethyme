"""Metric maths and the refusal of an incomplete pinned clone."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from scorecard import compare, metrics, pins  # noqa: E402
from scorecard.text import parse_text  # noqa: E402


def test_judge_scores_files_and_lines() -> None:
    items = [("a.md", [[1, 5]]), ("x.md", [[1, 2]]), ("b.md", [[90, 99]]), ("a.md", [[40, 50]])]
    truth = {"a.md": [(45, 48)], "b.md": [(1, 10)], "c.md": [(1, 2)]}

    merged = metrics.judge(items, truth)
    assert merged["file"]["hit1"] == 1 and merged["file"]["mrr"] == 1.0
    assert merged["file"]["p3"] == pytest.approx(2 / 3)
    assert merged["file"]["r8"] == pytest.approx(2 / 3)
    assert merged["file"]["ceil"] == 1.0
    assert merged["lines"]["mrr"] == 1.0 and merged["lines"]["r8"] == pytest.approx(1 / 3)

    passages = metrics.judge(items, truth, merge=False)
    assert passages["lines"]["hit3"] == 0 and passages["lines"]["mrr"] == 0.25

    assert merged["file"]["all8"] == 0  # c.md was never returned
    wanted = {"a.md": truth["a.md"]}
    assert metrics.judge(items, truth, primary=wanted)["lines"]["all8"] == 1
    assert metrics.judge(items, truth, primary={**wanted, "b.md": [(1, 10)]})["lines"]["all8"] == 0


def test_aggregate_excludes_uncovered_and_unsupported() -> None:
    hit = metrics.judge([("a", [[1, 1]])], {"a": [(1, 1)]})
    rows = [dict(hit, wall=float(n), error="", covered=True) for n in range(1, 11)]
    rows.append(dict(hit, wall=99.0, error="", covered=False))
    rows.append(dict(hit, wall=99.0, error="unsupported"))

    total = metrics.aggregate(rows)

    assert (total["n"], total["uncovered"], total["unsupported"]) == (10, 1, 1)
    assert (total["median_s"], total["p90_s"]) == (5.5, 9.0)
    assert total["file"]["hit1"] == 1 and total["file"]["p3"] == total["file"]["ceil"] == 0.333


def test_compare_flags_a_fall_and_no_movement() -> None:
    truth = {"a": [(1, 1)]}
    hit = metrics.judge([("a", [[1, 1]])], truth)
    miss = metrics.judge([], truth)
    base = {"suite": "code", "wall": 1.0, "error": ""}
    old = [dict(base, label="old", id=str(n), **hit) for n in range(20)]
    worse = [dict(base, label="new", id=str(n), **miss) for n in range(20)]
    equal = [dict(base, label="new", id=str(n), **hit) for n in range(20)]

    fell = compare.compare(old, worse, "old", "new")
    same = compare.compare(old, equal, "old", "new")

    assert fell["code"]["flag"].startswith("FELL SIGNIFICANTLY")
    assert same["code"]["flag"] == "NOTHING MOVED"


def test_verify_refuses_a_clone_with_missing_files(tmp_path: Path) -> None:
    identity = ["-c", "user.name=t", "-c", "user.email=t@localhost"]
    subprocess.run(["git", "init", "-q", str(tmp_path)], check=True)
    (tmp_path / "kept").write_text("k\n")
    (tmp_path / "lost").write_text("l\n")
    pins.git(tmp_path, "add", ".")
    pins.git(tmp_path, *identity, "commit", "-q", "-m", "two files")
    head = pins.git(tmp_path, "rev-parse", "HEAD").stdout.strip()
    assert pins.verify(tmp_path, head) == 2

    (tmp_path / "lost").unlink()

    with pytest.raises(SystemExit, match="1 tracked files are missing"):
        pins.verify(tmp_path, head)


def test_text_output_lists_every_file_an_agent_sees() -> None:
    text = """Explore - a navigation aid
Subsystems:
  1. Source locations to verify [navigation_only]

── 1. src/a.rs:3-9 (verified_span; matched: x)
3  fn a() {}
  indented source

── 2. src/b.rs (unresolved: missing)

Documentation (may be out of date):
  docs/a b.md:4-6

Also ranked, best first:
  src/c.rs:7
  src/d.rs
"""
    assert parse_text(text) == [
        ("src/a.rs", [[3, 9]]),
        ("src/b.rs", []),
        ("docs/a b.md", [[4, 6]]),
        ("src/c.rs", [[7, 7]]),
        ("src/d.rs", []),
    ]
