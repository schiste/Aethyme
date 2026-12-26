"""Resuming a run must preserve the inputs that prepared its attempts."""

from pathlib import Path

import pytest
from runner_support import run_suite, write_suite


@pytest.mark.parametrize(
    "extra",
    [("--start", "repo"), ("--provider-arg", "claude=--changed"), ("--work-root", "other")],
)
def test_overrides_cannot_mix_prepared_and_pending_trials(tmp_path, monkeypatch, extra):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = "max_trials = 2\nmax_agents = 1\nmax_tokens = 5000\nmax_wall_seconds = 60"
    suite = write_suite(tmp_path, limits=limits)
    suite.write_text(suite.read_text().replace("[suite]", "[suite]\nrepetitions = 2"))
    code, _, before = run_suite(tmp_path, suite, "--until", "prepare")
    assert code == 0 and [t["status"] for t in before["trials"]] == ["prepared", "pending"]
    if extra[0] == "--work-root":
        extra = (extra[0], str(tmp_path / "other"))
    assert run_suite(tmp_path, suite, *extra) == (2, None, before)
    assert not (tmp_path / "work" / "slot-1" / "repo" / "result.txt").exists()
    assert run_suite(tmp_path, suite, "--start", "parent")[1]["arms"]["control"]["successes"] == 2


@pytest.mark.parametrize("filename", ["prompt", "fixture/value", "hidden_answer.py", "setup.sh"])
def test_inputs_are_bound_by_content_not_only_suite_text(tmp_path, monkeypatch, filename):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path, arms='setup = [["sh", "{suite_dir}/setup.sh"]]')
    suite.write_text(suite.read_text().replace(
        'prompt = "Write 42 into result.txt."', 'prompt_file = "prompt"\nfixture = "fixture"'
    ))
    (tmp_path / "fixture").mkdir()
    (tmp_path / "fixture/value").write_text("a")
    (tmp_path / "prompt").write_text("run")
    (tmp_path / "setup.sh").write_text("true")
    code, _, state = run_suite(tmp_path, suite, "--until", "prepare")
    assert code == 0
    target = tmp_path / filename
    target.write_text(target.read_text() + "\n")
    assert run_suite(tmp_path, suite) == (2, None, state)
    assert Path(state["claimed"][0]).exists()
