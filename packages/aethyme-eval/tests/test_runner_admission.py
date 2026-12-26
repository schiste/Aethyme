"""Empty work and unresolved trust must never appear successful."""

import json

import pytest
from runner_support import run_suite, write_suite


@pytest.mark.parametrize("options", [(), ("--dry-run",)])
@pytest.mark.parametrize(
    "setting, expected",
    [
        ("opt_in", "select"),
        ("0", "positive integer"),
        ("-1", "positive integer"),
        ("false", "positive integer"),
    ],
)
def test_empty_plan_is_refused_before_scheduling(tmp_path, capsys, setting, expected, options):
    suite = write_suite(tmp_path, arms="opt_in = true" if setting == "opt_in" else "")
    if setting != "opt_in":
        suite.write_text(suite.read_text().replace("[suite]", f"[suite]\nrepetitions = {setting}"))
    assert run_suite(tmp_path, suite, *options) == (2, None, None)
    assert expected in capsys.readouterr().err
    assert not (tmp_path / "work").exists()


def test_resuming_blocked_trust_keeps_an_explicit_halt(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path, fake='attempts = ["trust", "success"]')
    assert run_suite(tmp_path, suite)[0] == 3
    path = tmp_path / "run" / "state.json"
    original = json.loads(path.read_text())
    path.write_text(json.dumps({**original, "halted": None}))
    code, report, saved = run_suite(tmp_path, suite)
    assert code == 3
    assert "run-clean" in report["halted"] and "new --run-dir" in report["halted"]
    assert report["halted"] == original["halted"]
    assert saved["trials"] == original["trials"]
