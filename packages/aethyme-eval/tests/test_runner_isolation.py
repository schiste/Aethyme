"""Private state and the environment exposed to candidate code."""

import json
import os
import stat
from unittest.mock import patch

import pytest

from aethyme_eval.runner import state
from aethyme_eval.runner.scoring import score_hidden


def test_hidden_check_imports_result_without_operator_environment(tmp_path, monkeypatch):
    monkeypatch.setenv("OPERATOR_MARKER", "not-for-checks")
    candidate = tmp_path / "candidate"
    candidate.mkdir()
    (candidate / "answer.py").write_text(
        "import os\nassert 'OPERATOR_MARKER' not in os.environ\n"
        "assert os.path.samefile(os.environ['HOME'], os.getcwd())\n"
    )
    check = tmp_path / "check.py"
    check.write_text(
        "import unittest\nclass Hidden(unittest.TestCase):\n"
        "    def test_import(self):\n        __import__('answer')\n"
    )
    assert score_hidden(check, candidate)


def test_save_keeps_state_private_and_preserves_resume_data(tmp_path):
    record = {"launch_env": {"SYNTHETIC": "sample"}}
    path = tmp_path / "state.json"
    path.write_text("{}")
    path.chmod(0o644)
    previous = os.umask(0o022)
    try:
        state.save(tmp_path, record)
    finally:
        os.umask(previous)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert json.loads(path.read_text()) == record


def test_save_ignores_stale_partial_symlink(tmp_path):
    other = tmp_path / "other"
    other.write_text("keep")
    (tmp_path / "state.json.partial").symlink_to(other)
    state.save(tmp_path, {"status": "active"})
    assert other.read_text() == "keep"
    assert not (tmp_path / "state.json").is_symlink()


def test_save_error_keeps_prior_state_and_cleans_up(tmp_path):
    state.save(tmp_path, {"status": "active"})
    with patch("os.replace", side_effect=OSError("disk error")):
        with pytest.raises(OSError, match="disk error"):
            state.save(tmp_path, {"status": "done"})
    assert list(tmp_path.iterdir()) == [tmp_path / "state.json"]
    assert json.loads((tmp_path / "state.json").read_text()) == {"status": "active"}
