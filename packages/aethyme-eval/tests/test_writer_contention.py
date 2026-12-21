"""Check isolated fixture behavior, fail-closed validation and optional real CLI."""

import json
import os
import subprocess
from pathlib import Path

import pytest

from scripts import writer_checks
from scripts.measure_writer_contention import measure
from scripts.writer_fixture import environment


def test_environment_is_private(tmp_path, monkeypatch):
    monkeypatch.setenv("AETHYME_BROKER_DB", "/outside/broker.db")
    monkeypatch.setenv("GIT_DIR", "/outside/git")
    env = environment(tmp_path)
    assert "AETHYME_BROKER_DB" not in env and "GIT_DIR" not in env
    assert env["HOME"] == str(tmp_path / "home")
    assert env["AETHYME_HOST_STATE_DIR"] == str(tmp_path / "state")
    assert env["GIT_ALLOW_PROTOCOL"] == "file"
    assert subprocess.run(["gh", "pr", "list"], env=env).returncode == 64


def test_measure_rejects_unbounded_rounds(tmp_path):
    for rounds in (0, 11):
        with pytest.raises(ValueError, match="rounds"):
            measure(tmp_path / "missing-binary", tmp_path, rounds)


def test_verify_rejects_lost_lease(monkeypatch):
    response = {"leases": [{"session_id": 1, "path": "shared.txt"}], "overlaps": []}
    process = subprocess.CompletedProcess([], 0, json.dumps(response), "")
    monkeypatch.setattr(writer_checks, "run", lambda *_: (process, 0, 1))
    with pytest.raises(RuntimeError, match="Unexpected durable leases"):
        writer_checks.verify_leases(None, None, {}, ["1", "2"])
    writer_checks.verify_leases(None, None, {}, ["1"])


def test_real_broker_writer_contention(tmp_path):
    binary = os.environ.get("AETHYME_WRITER_TRIAL_BINARY")
    if not binary:
        pytest.skip("Set AETHYME_WRITER_TRIAL_BINARY to the isolated trial executable")
    result = measure(Path(binary).resolve(), tmp_path, 2)
    assert result["claims_attempted"] == result["claims_accepted"] == 4
    assert result["worktree_isolation_verified"] and result["lease_release_verified"]
    assert result["sqlite_quick_check"] == "ok"
    assert all(sample["overlap_ms"] > 0 for sample in result["samples"])
    assert not list(tmp_path.iterdir())
