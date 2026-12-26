"""An unconfirmed close is an incomplete run, even after a successful turn."""

import json
from pathlib import Path
from unittest.mock import Mock

from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner.backend_fake import FakeBackend


def test_failed_close_retains_workspace_and_blocks_scoring_and_reuse(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = "max_trials = 2\nmax_agents = 1\nmax_tokens = 5000\nmax_wall_seconds = 60"
    suite = write_suite(tmp_path, limits=limits)
    suite.write_text(suite.read_text().replace("[suite]", "[suite]\nrepetitions = 2"))
    with monkeypatch.context() as blocked:
        blocked.setattr(FakeBackend, "close", Mock(side_effect=OSError("close refused")))
        code, report, state = run_suite(tmp_path, suite)
        assert code != 0 and report is None
        first, second = state["trials"]
        assert first["status"] == "running" and not second["attempts"]
        attempt = first["attempts"][0]
        agent = attempt["agents"][0]
        assert agent["close_error"] == "close refused" and not agent["closed"]
        assert (Path(agent["repo"]) / "result.txt").read_text() == "42"
        assert not (Path(attempt["directory"]) / "result").exists()
    code, report, state = run_suite(tmp_path, suite)
    assert code == 0 and report["arms"]["control"]["successes"] == 2
    agent = state["trials"][0]["attempts"][0]["agents"][0]
    assert agent["closed"] and "close_error" not in agent


def test_run_clean_preserves_files_until_every_handle_closes(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    _, _, state = run_suite(tmp_path, suite, "--keep-slots")
    agent = state["trials"][0]["attempts"][0]["agents"][0]
    agent["closed"] = False
    (tmp_path / "run" / "state.json").write_text(json.dumps(state))
    args = ["run-clean", str(tmp_path / "run")]
    with monkeypatch.context() as blocked:
        blocked.setattr(FakeBackend, "close", Mock(side_effect=OSError("close refused")))
        assert main(args) == 1
        assert (Path(agent["repo"]) / "result.txt").read_text() == "42"
    assert main(args) == 0
    assert not Path(agent["repo"]).exists()
