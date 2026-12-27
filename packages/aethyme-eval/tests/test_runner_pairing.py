from collections import Counter

from runner_support import run_suite, write_suite

from aethyme_eval.runner.plan import expand
from aethyme_eval.runner.suite import load_suite

ARMS = '[arms.treatment]\nsetup = [["sh", "-c", "echo x > AGENTS.md"]]'


def test_arm_order_is_seeded_and_balanced(tmp_path):
    suite = write_suite(tmp_path, arms=ARMS)
    suite.write_text(suite.read_text().replace("[suite]\n", "[suite]\nrepetitions = 8\n"))
    first = expand(load_suite(suite), ["control", "treatment"])
    assert first == expand(load_suite(suite), ["control", "treatment"])
    assert Counter((t["arm"], t["position"]) for t in first) == {
        ("control", 0): 4,
        ("control", 1): 4,
        ("treatment", 0): 4,
        ("treatment", 1): 4,
    }


def test_unintended_setup_difference_refuses_the_comparison(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path, arms=ARMS)
    _, report, _ = run_suite(tmp_path, suite)
    assert report["comparison_refused"] == ["files differs between arms control and treatment"]
    assert report["paired"] == {}
    (tmp_path / "again").mkdir()
    suite = write_suite(tmp_path / "again", arms=ARMS + '\nintends = ["files"]')
    _, report, _ = run_suite(tmp_path / "again", suite)
    assert report["comparison_refused"] == []
    for setup in report["recorded_setup"].values():
        assert setup["cli"] == {"claude": "fake"}
        assert set(setup["launch"]) == {"claude"}
    assert report["paired"]["treatment - control"]["input"] == {
        "pairs": 1,
        "dropped_unknown": 0,
        "mean": 0.0,
        "median": 0,
        "ci95": None,
    }


def test_control_arm_with_tool_files_is_refused_and_hook_database_recorded(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path, arms='setup = [["sh", "-c", "echo x > AGENTS.md"]]')
    assert run_suite(tmp_path, suite)[0] == 2
    (tmp_path / "hook").mkdir()
    suite = write_suite(
        tmp_path / "hook",
        fake='[fake.answer]\nfiles = { "result.txt" = "42", ".aethyme/broker.db" = "" }',
    )
    _, report, _ = run_suite(tmp_path / "hook", suite)
    assert report["arms"]["control"]["aethyme_hook_ran"] == 1
    assert any("not 'without Aethyme'" in note for note in report["limits_of_this_result"])
