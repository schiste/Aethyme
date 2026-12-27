"""Presentation and location changes cannot establish an independent repeat."""

from copy import deepcopy

import pytest

from aethyme_eval.improve import execute
from aethyme_eval.improve.cycle import cycle
from test_improve import fixture


@pytest.mark.parametrize("change", ["relocate", "metadata", "order"])
def test_repeat_must_change_measured_evidence(tmp_path, change):
    bundle = fixture()
    run = bundle["run"]["report"]
    run["profile"].update(source="physical", qualified=True, unknown_physical_metrics=[])
    run["sentinel"]["source"] = "run/original.json"
    run["sentinel"]["rows"].append({"status": "pass", "cost_ratio": 0.97})
    run["sentinel"]["summary"]["total"] = 2
    repeat = deepcopy(run)
    if change == "relocate":
        repeat["sentinel"]["source"] = "archive/copy.json"
    elif change == "metadata":
        repeat["sentinel"]["rows"][0]["note"] = "new label"
        repeat["agent"]["path"] = "archive/agent.json"
    else:
        repeat["sentinel"]["rows"].reverse()
    bundle["verify"]["report"] = repeat
    path = tmp_path / "ledger.db"
    with pytest.raises(ValueError, match="replayed evidence"):
        cycle(path, bundle)
    (row,) = execute(path, "history", {})
    assert row["stage"] == "compare" and not row["verified_gain"]
    assert row["cost"] == 4
