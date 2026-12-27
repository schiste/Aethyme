"""Losing the runner at the first marker publication must leave recovery possible."""

import ast
import errno
import inspect
import json
import multiprocessing
import os
from pathlib import Path
from unittest.mock import patch

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner import slots


def test_claim_checkpoints_before_publication():
    tree = ast.parse(inspect.getsource(slots.claim))
    calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)]
    checkpoint, = [node.lineno for node in calls if ast.unparse(node.func) == "checkpoint"]
    assert checkpoint < min(node.lineno for node in calls if ast.unparse(node.func) == "write_json")


def _crash_at_publication(root, suite, after):
    replace = os.replace

    def publish(source, target):
        if Path(target).name != slots.MARKER:
            return replace(source, target)
        if after:
            replace(source, target)
        # No Python finally blocks, temporary-file cleanup or graceful shutdown.
        os._exit(73)

    with patch("os.replace", publish):
        run_suite(root, suite, "--until", "prepare")


@pytest.mark.parametrize("after", [False, True])
def test_first_marker_survives_abrupt_exit(tmp_path, monkeypatch, after):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    child = multiprocessing.get_context("spawn").Process(
        target=_crash_at_publication, args=(tmp_path, suite, after)
    )
    child.start()
    child.join(15)
    try:
        assert child.exitcode == 73
    finally:
        if child.is_alive():
            child.kill()
            child.join()
    slot = tmp_path / "work" / "slot-1"
    saved = json.loads((tmp_path / "run" / "state.json").read_text())
    assert saved["claimed"] == [str(slot.resolve())]
    assert (slot / slots.MARKER).exists() is after
    if after:
        assert slots.owned(slot, saved["run_id"])
        assert run_suite(tmp_path, suite, "--run-dir", str(tmp_path / "other"))[0] == 2
    else:
        foreign = slot / "foreign"
        foreign.write_text("keep")
        assert main(["run-clean", str(tmp_path / "run")]) == 1
        assert run_suite(tmp_path, suite)[0] == 2
        assert foreign.read_text() == "keep"
        foreign.unlink()
    code, report, recovered = run_suite(tmp_path, suite)
    assert recovered["run_id"] == saved["run_id"]
    assert code == 0 and report["arms"]["control"]["successes"] == 1
    assert not slot.exists()


def test_uncheckpointed_intent_cannot_publish(tmp_path):
    state = {"run_id": "first", "created_dirs": [], "claimed": []}

    def unavailable():
        raise OSError("checkpoint unavailable")

    with pytest.raises(OSError, match="checkpoint unavailable"):
        slots.claim(tmp_path / "slot", state, "attempt", checkpoint=unavailable)
    assert not (tmp_path / "slot" / slots.MARKER).exists()


def test_mount_can_still_publish_from_inside_slot(tmp_path, monkeypatch):
    state = {"run_id": "first", "created_dirs": [], "claimed": []}
    replace = os.replace

    def mounted(source, target):
        if Path(source).parent != Path(target).parent:
            raise OSError(errno.EXDEV, "separate mount")
        replace(source, target)

    monkeypatch.setattr(os, "replace", mounted)
    slots.claim(tmp_path / "slot", state, "attempt", checkpoint=lambda: None)
    assert slots.owned(tmp_path / "slot", "first", claim_id="attempt")
