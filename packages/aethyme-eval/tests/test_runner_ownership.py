"""A runner root lock ends at process exit. Prepared work must survive it."""

import json

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner.slots import MARKER


def test_prepared_slot_is_reserved_between_invocations(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    assert run_suite(tmp_path, suite, "--until", "prepare")[0] == 0
    slot = tmp_path / "work" / "slot-1"
    before = (slot / MARKER).read_bytes()
    sentinel = slot / "repo" / "keep"
    sentinel.write_text("first")
    assert run_suite(tmp_path, suite, "--run-dir", str(tmp_path / "b"), "--until", "prepare")[0] == 2
    assert sentinel.read_text() == "first" and before == (slot / MARKER).read_bytes()
    assert run_suite(tmp_path, suite)[1]["arms"]["control"]["successes"] == 1


@pytest.mark.parametrize("changed", ["run_id", "claim_id"])
def test_resume_checks_current_marker_before_launch(tmp_path, monkeypatch, changed):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    assert run_suite(tmp_path, suite, "--until", "prepare")[0] == 0
    slot = tmp_path / "work" / "slot-1"
    marker = json.loads((slot / MARKER).read_text())
    marker[changed] = "other"
    (slot / MARKER).write_text(json.dumps(marker))
    assert run_suite(tmp_path, suite, "--keep-slots")[0] == 2
    assert not (slot / "repo" / "result.txt").exists()
    assert json.loads((slot / MARKER).read_text()) == marker


def test_clean_releases_only_empty_existing_slots(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    slot = tmp_path / "work" / "slot-1"
    slot.mkdir(parents=True)
    assert run_suite(tmp_path, suite, "--keep-slots")[0] == 0
    assert main(["run-clean", str(tmp_path / "run")]) == 0
    assert main(["run-clean", str(tmp_path / "run")]) == 0
    foreign = slot / "other"
    foreign.write_text("safe")
    args = ("--run-dir", str(tmp_path / "b"))
    assert run_suite(tmp_path, suite, *args)[0] == 2
    assert foreign.read_text() == "safe"
    foreign.unlink()
    assert run_suite(tmp_path, suite, *args)[0] == 0
