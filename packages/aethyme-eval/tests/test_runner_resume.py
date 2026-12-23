import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.runner.backend_fake import FakeBackend


def test_interrupted_run_resumes_without_repeating_finished_trials(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = "max_trials = 3\nmax_wall_seconds = 60\nmax_tokens = 100000\nmax_agents = 1"
    suite = write_suite(tmp_path, limits=limits)
    suite.write_text(suite.read_text().replace("[suite]\n", "[suite]\nrepetitions = 3\n"))
    real, launched = FakeBackend.launch, []

    def launch(self, spec, record):
        real(self, spec, record)
        launched.append(spec["task"] + spec["key"])
        if len(launched) == 2:
            raise KeyboardInterrupt

    monkeypatch.setattr(FakeBackend, "launch", launch)
    with pytest.raises(KeyboardInterrupt):
        run_suite(tmp_path, suite)
    code, report, state = run_suite(tmp_path, suite)
    assert code == 0 and report["arms"]["control"]["successes"] == 3
    assert len(set(launched)) == len(launched) == 3
    assert all(len(t["attempts"]) == 1 for t in state["trials"])
