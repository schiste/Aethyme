"""Private host receipts can distinguish identical, independently acquired observations."""

import json
from copy import deepcopy

import pytest
from test_improve import fixture

from aethyme_eval.improve import digest, execute


def capture(directory, action, data, ident):
    target = directory / f"{data['id']}.{action}.json"
    target.write_text(json.dumps({"capture_id": ident, "binding": digest([action, data])}))
    target.chmod(0o600)
    return target


def compared(tmp_path, *, collector=True):
    path = tmp_path / "ledger.db"
    directory = tmp_path / "ledger.db.captures"
    if collector:
        directory.mkdir(mode=0o700)
    bundle = fixture()
    plan = execute(path, "plan", bundle["plan"])
    pins = {"id": plan["id"], "pin": plan["pin"]}
    execute(path, "baseline", bundle["baseline"] | pins)
    run = bundle["run"] | pins
    run["report"]["profile"].update(source="physical", qualified=True, unknown_physical_metrics=[])
    if collector:
        capture(directory, "run", run, "a" * 32)
    execute(path, "run", run)
    execute(path, "compare", pins)
    return path, directory, run


def test_equal_observations_can_come_from_disjoint_captures(tmp_path):
    path, directory, run = compared(tmp_path)
    capture(directory, "verify", run, "b" * 32)
    verified = execute(path, "verify", deepcopy(run))
    assert verified["verified_gain"] and verified["cost"] == 6
    capture(directory, "followup", run, "a" * 32)
    with pytest.raises(ValueError, match="replayed evidence"):
        execute(path, "followup", run)
    (stored,) = execute(path, "history", {})
    assert stored["cost"] == 6 and stored["persistence"] is None
    assert "capture" not in json.dumps(stored) and "b" * 32 not in json.dumps(stored)


@pytest.mark.parametrize(
    "change",
    ["late", "missing", "reused", "removed", "binding", "symlink", "public", "invalid", "large"],
)
def test_no_implicit_collector_switch_or_unbound_receipt(tmp_path, change):
    path, directory, verify = compared(tmp_path, collector=change != "late")
    verify["report"]["sentinel"]["rows"][0]["cost_ratio"] = 0.96
    if change == "late":
        directory.mkdir(mode=0o700)
    if change == "removed":
        directory.rename(tmp_path / "archived")
    elif change != "missing":
        ident = ("a" if change == "reused" else "b") * 32
        target = capture(directory, "verify", verify, "invalid" if change == "invalid" else ident)
        if change == "binding":
            verify["report"]["agent"]["path"] = "swapped"
        if change == "symlink":
            target.symlink_to(target.rename(tmp_path / "other.json"))
        if change == "public":
            target.chmod(0o644)
        if change == "large":
            target.write_text(target.read_text() + " " * 4096)
    with pytest.raises(ValueError, match="capture|replayed evidence"):
        execute(path, "verify", verify)
    (stored,) = execute(path, "history", {})
    assert stored["stage"] == "compare" and stored["cost"] == 4


@pytest.mark.parametrize("change", ["current", "key", "numeric", "slice"])
def test_annotations_are_not_independent_captures(tmp_path, change):
    path = tmp_path / "ledger.db"
    bundle = fixture()
    plan = execute(path, "plan", bundle["plan"])
    pins = {"id": plan["id"], "pin": plan["pin"]}
    execute(path, "baseline", bundle["baseline"] | pins)
    run = bundle["run"] | pins
    report = run["report"]
    report["sentinel"]["rows"][0].update(key={"model": "same"}, current={"total_tokens": 70})
    report["retrieval"]["private_a"] = deepcopy(report["retrieval"]["all"])
    execute(path, "run", run)
    execute(path, "compare", pins)
    if change == "slice":
        report["retrieval"]["private_b"] = report["retrieval"].pop("private_a")
    elif change == "numeric":
        report["sentinel"]["rows"][0]["current"]["total_tokens"] = 70.0
    else:
        report["sentinel"]["rows"][0][change]["comment"] = "copy"
    with pytest.raises(ValueError, match="replayed evidence"):
        execute(path, "verify", run)
