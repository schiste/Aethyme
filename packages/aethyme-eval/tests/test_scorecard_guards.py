"""A comparison or run that measured nothing must be INVALID, not quietly unchanged."""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from scorecard import compare, metrics  # noqa: E402

TRUTH = {"a": [(1, 1)]}
HIT = metrics.judge([("a", [[1, 1]])], TRUTH)
MISS = metrics.judge([], TRUTH)


def test_no_hits_on_either_side_is_invalid() -> None:
    base = {"suite": "code", "wall": 1.0, "error": ""}
    rows = [dict(base, label=label, id=str(n), **MISS) for label in ("old", "new") for n in range(20)]

    outcome = compare.compare(rows, rows, "old", "new")

    assert outcome["code"]["flag"].startswith("INVALID")


def test_errors_on_over_a_tenth_of_a_suite_are_invalid() -> None:
    base = {"suite": "code", "wall": 1.0}
    rows = [
        dict(base, label=label, id=str(n), error="timeout" if label == "new" and n < 3 else "", **HIT)
        for label in ("old", "new")
        for n in range(20)
    ]
    unsupported = [dict(base, label="new", id="d", suite="doc-scan", error="unsupported", **MISS)]

    assert list(compare.invalid_runs(rows + unsupported)) == [("code", "new")]
    assert compare.compare(rows, rows, "old", "new")["code"]["flag"].startswith("INVALID")
