import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.runner.finish import worst

CASES = (
    ('attempts = ["success"]', "completed", 1),
    ('attempts = ["fail"]', "failed_task", 1),
    ('attempts = ["trust"]', "blocked_trust", 1),
    ('attempts = ["approval"]', "blocked_approval", 1),
    ('attempts = ["rate"]', "rate_limited", 1),
    ('attempts = ["launch_fail", "success"]', "completed", 2),
    ('attempts = ["lost"]', "infrastructure_error", 2),
    ('attempts = ["launch_fail"]', "launch_failed", 2),
)


@pytest.mark.parametrize("script,outcome,attempts", CASES)
def test_outcome_and_retry_rule(tmp_path, monkeypatch, script, outcome, attempts):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = "max_trials = 1\nmax_wall_seconds = 60\nmax_tokens = 100000\nstall_seconds = 0.4"
    suite = write_suite(
        tmp_path, limits=limits, fake=f'[fake.answer]\n{script}\nfiles = {{ "result.txt" = "42" }}'
    )
    _, report, state = run_suite(tmp_path, suite)
    trial = state["trials"][0]
    assert (trial["outcome"], len(trial["attempts"])) == (outcome, attempts)
    assert len(report["unsuccessful"]) == (outcome != "completed")


@pytest.mark.parametrize(
    "kind,limit", (("hang", "stall_seconds = 0.3"), ("slow", "trial_deadline_seconds = 0.5"))
)
def test_stall_and_deadline_time_out_without_retry(tmp_path, monkeypatch, kind, limit):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    limits = f"max_trials = 1\nmax_wall_seconds = 60\nmax_tokens = 100000\n{limit}"
    suite = write_suite(tmp_path, limits=limits, fake=f'[fake.answer]\nattempts = ["{kind}"]')
    _, _, state = run_suite(tmp_path, suite)
    assert state["trials"][0]["outcome"] == "timed_out"
    assert len(state["trials"][0]["attempts"]) == 1
    assert all(a["closed"] for a in state["trials"][0]["attempts"][0]["agents"])


@pytest.mark.parametrize(
    "outcomes", [("rate_limited", "launch_failed"), ("launch_failed", "rate_limited")]
)
def test_launch_failure_takes_priority_over_rate_limit(outcomes):
    attempt = {"agents": [{"outcome": outcome} for outcome in outcomes]}
    assert worst(attempt) == "launch_failed"


@pytest.mark.parametrize("outcome", ["completed", "failed_task"])
def test_no_runner_failure_preserves_attempt_result(outcome):
    assert worst({"agents": [{"outcome": outcome}], "outcome": outcome}) == outcome
