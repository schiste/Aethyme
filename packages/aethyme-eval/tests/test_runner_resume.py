import os
import signal

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.runner.backend_fake import FakeBackend
from aethyme_eval.runner.plan import select_arms
from aethyme_eval.runner.suite import load_suite


class Crash(Exception):
    """The runner died without a chance to clean up."""


def test_crashed_run_resumes_without_repeating_finished_trials(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = "max_trials = 3\nmax_wall_seconds = 60\nmax_tokens = 100000\nmax_agents = 1"
    suite = write_suite(tmp_path, limits=limits)
    suite.write_text(suite.read_text().replace("[suite]\n", "[suite]\nrepetitions = 3\n"))
    real, launched = FakeBackend.launch, []

    def launch(self, spec, record):
        real(self, spec, record)
        launched.append(spec["task"] + spec["key"])
        if len(launched) == 2:
            raise Crash

    monkeypatch.setattr(FakeBackend, "launch", launch)
    with pytest.raises(Crash):
        run_suite(tmp_path, suite)
    code, report, state = run_suite(tmp_path, suite)
    assert code == 0 and report["arms"]["control"]["successes"] == 3
    assert len(set(launched)) == len(launched) == 3
    assert all(len(t["attempts"]) == 1 for t in state["trials"])


def test_services_stop_with_the_runner_and_opt_in_arms_need_naming(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    arms = """service = [["sh", "-c", "echo $$ >> '{suite_dir}/service.pid'; exec sleep 60"]]
[arms.manual]
opt_in = true"""
    path = write_suite(tmp_path, arms=arms)
    assert select_arms(load_suite(path), None) == ["control"]
    assert select_arms(load_suite(path), ["manual"]) == ["manual"]
    assert run_suite(tmp_path, path)[0] == 0
    pid = int((tmp_path / "service.pid").read_text().split()[0])
    with pytest.raises(ProcessLookupError):
        os.kill(pid, 0)


def test_stopped_run_closes_its_tabs_and_starts_the_trial_again(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    real, launched, closed = FakeBackend.launch, [], []

    def launch(self, spec, record):
        real(self, spec, record)
        launched.append(spec["key"])
        if len(launched) == 1:
            os.kill(os.getpid(), signal.SIGTERM)

    monkeypatch.setattr(FakeBackend, "launch", launch)
    monkeypatch.setattr(FakeBackend, "close", lambda self, spec, handle: closed.append(spec["key"]))
    code, report, state = run_suite(tmp_path, suite)
    assert code == 130 and report is None
    assert closed == launched and len(closed) == 1
    assert state["trials"][0]["status"] == "pending"
    code, report, state = run_suite(tmp_path, suite)
    assert code == 0 and report["arms"]["control"]["successes"] == 1
    assert closed == launched and len(closed) == 2
